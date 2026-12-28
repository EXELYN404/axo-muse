//! The Axo Pass claim verifier.
//!
//! This is the only component that holds secrets: the Trakteer creator key and
//! the Ed25519 private key. It reads a settled support, checks that the support
//! message carries the asking device, refuses an order that is already bound to
//! a different device, and signs `device_id|order_id|expires_at`. Clients only
//! ever receive that signed claim and verify it with the matching public key,
//! so an extracted client cannot mint a pass for any device.

use std::path::Path;

use anyhow::{Context, Result};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use rusqlite::{params, Connection, OptionalExtension};

use axo_billing::trakteer::Support;
use axo_billing::{claim_payload, Claim, CLAIM_KEY_ID, PERIOD_DAYS, PRICE_IDR};

const DAY: i64 = 86_400;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(value: &str) -> Result<Vec<u8>> {
    let value = value.trim().trim_start_matches("0x");
    if value.len() % 2 != 0 {
        anyhow::bail!("hex string has an odd length");
    }
    (0..value.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&value[index..index + 2], 16)
                .with_context(|| format!("{value} is not hex"))
        })
        .collect()
}

/// Holds the signing key. `seed_hex` is the only thing worth protecting; the
/// public half is printed at startup and pinned into every client build.
pub struct Issuer {
    key: SigningKey,
}

impl Issuer {
    pub fn generate() -> Self {
        let mut rng = rand_core::OsRng;
        Self {
            key: SigningKey::generate(&mut rng),
        }
    }

    pub fn from_seed_hex(seed: &str) -> Result<Self> {
        let bytes = unhex(seed)?;
        let seed: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("an Ed25519 seed is 32 bytes"))?;
        Ok(Self {
            key: SigningKey::from_bytes(&seed),
        })
    }

    pub fn seed_hex(&self) -> String {
        hex(&self.key.to_bytes())
    }

    pub fn public_hex(&self) -> String {
        hex(self.key.verifying_key().as_bytes())
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.key.verifying_key()
    }

    /// Loads the seed from a file, creating it with owner-only permissions when
    /// the file does not exist yet.
    pub fn load_or_create(path: &Path) -> Result<(Self, bool)> {
        if let Ok(seed) = std::fs::read_to_string(path) {
            if !seed.trim().is_empty() {
                return Ok((Self::from_seed_hex(&seed)?, false));
            }
        }
        let issuer = Self::generate();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::write(path, issuer.seed_hex())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok((issuer, true))
    }

    pub fn sign(&self, device_id: &str, order_id: &str, expires_at: i64, amount_idr: i64, email: Option<String>) -> Claim {
        let payload = claim_payload(device_id, order_id, expires_at);
        Claim {
            device_id: device_id.to_string(),
            order_id: order_id.to_string(),
            expires_at,
            amount_idr,
            supporter_email: email,
            signature: hex(&self.key.sign(payload.as_bytes()).to_bytes()),
            key_id: CLAIM_KEY_ID.to_string(),
        }
    }
}

/// Order and device bindings. This is what makes one payment unlock one device:
/// the first claim wins and every later claim for that order is refused.
pub struct Bindings {
    conn: Connection,
}

impl Bindings {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        Self::from_connection(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS orders (
               order_id TEXT PRIMARY KEY,
               device_id TEXT NOT NULL,
               supporter_email TEXT,
               amount_idr INTEGER NOT NULL,
               expires_at INTEGER NOT NULL,
               bound_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS devices (
               device_id TEXT PRIMARY KEY,
               expires_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL
             );",
        )?;
        Ok(Self { conn })
    }

    pub fn order_owner(&self, order_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT device_id FROM orders WHERE order_id = ?1",
                params![order_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The pass this device already holds, so a renewal extends instead of
    /// resetting.
    pub fn device_expiry(&self, device_id: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT expires_at FROM devices WHERE device_id = ?1",
                params![device_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn bind(&self, order_id: &str, device_id: &str, email: Option<&str>, amount_idr: i64, expires_at: i64, now: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO orders (order_id, device_id, supporter_email, amount_idr, expires_at, bound_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(order_id) DO UPDATE SET expires_at = ?5",
            params![order_id, device_id, email, amount_idr, expires_at, now],
        )?;
        self.conn.execute(
            "INSERT INTO devices (device_id, expires_at, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(device_id) DO UPDATE SET expires_at = ?2, updated_at = ?3",
            params![device_id, expires_at, now],
        )?;
        Ok(())
    }
}

#[derive(Debug)]
pub enum IssueError {
    AlreadyBoundToAnotherDevice,
    DeviceNotBound,
    InvalidDeviceId,
    AmountTooLow { paid_idr: i64 },
    NotSettled { status: String },
    Storage(String),
}

impl std::fmt::Display for IssueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyBoundToAnotherDevice => {
                write!(f, "this Trakteer order is already bound to another device")
            }
            Self::DeviceNotBound => write!(
                f,
                "paste this device id into the Trakteer support message, then verify again"
            ),
            Self::InvalidDeviceId => write!(f, "that is not an Axo device id"),
            Self::AmountTooLow { paid_idr } => write!(
                f,
                "the support is Rp {paid_idr}, Axo Pass needs Rp {PRICE_IDR}"
            ),
            Self::NotSettled { status } => {
                write!(f, "this support is not settled yet ({status})")
            }
            Self::Storage(message) => write!(f, "cannot read the binding store: {message}"),
        }
    }
}

impl std::error::Error for IssueError {}

/// `AXO-8F92-31A4`, with any spacing or case.
pub fn is_device_id(value: &str) -> bool {
    // `AXO-8F92-31A4` normalizes to `AXO` plus eight hex digits.
    let normalized = axo_billing::trakteer::normalize(value);
    normalized.len() == 11
        && normalized.starts_with("AXO")
        && normalized[3..].chars().all(|c| c.is_ascii_hexdigit())
}

pub fn order_key(support: &Support, query: &str) -> String {
    support
        .order_id
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            if support.id.trim().is_empty() {
                query.trim().to_string()
            } else {
                format!("support-{}", support.id)
            }
        })
}

/// Validates a settled support and signs the claim for `device_id`.
pub fn issue(
    bindings: &Bindings,
    issuer: &Issuer,
    support: &Support,
    device_id: &str,
    query: &str,
    now: i64,
) -> Result<Claim, IssueError> {
    // The claim echoes the id exactly as the client sent it; comparisons use
    // the normalized form so `axo 8f92 31a4` still matches `AXO-8F92-31A4`.
    let device = device_id.trim().to_string();
    if !is_device_id(&device) {
        return Err(IssueError::InvalidDeviceId);
    }
    if !support.is_settled() {
        return Err(IssueError::NotSettled {
            status: support.status.clone().unwrap_or_else(|| "unknown".into()),
        });
    }
    let paid = support.amount_idr();
    if paid < PRICE_IDR {
        return Err(IssueError::AmountTooLow { paid_idr: paid });
    }
    if !support.binds_device(&device) {
        return Err(IssueError::DeviceNotBound);
    }

    let order = order_key(support, query);
    let owner = bindings
        .order_owner(&order)
        .map_err(|error| IssueError::Storage(error.to_string()))?;
    if let Some(owner) = owner {
        if axo_billing::trakteer::normalize(&owner) != device {
            return Err(IssueError::AlreadyBoundToAnotherDevice);
        }
    }

    let previous = bindings
        .device_expiry(&device)
        .map_err(|error| IssueError::Storage(error.to_string()))?
        .filter(|expires| *expires > now)
        .unwrap_or(now);
    let expires = previous + PERIOD_DAYS * DAY;
    bindings
        .bind(&order, &device, support.email.as_deref(), paid, expires, now)
        .map_err(|error| IssueError::Storage(error.to_string()))?;
    Ok(issuer.sign(&device, &order, expires, paid, support.email.clone()))
}
