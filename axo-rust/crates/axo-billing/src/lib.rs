//! Axo Pass: device binding, verifier-signed claims, and quota enforcement.
//!
//! Three layers keep a single Trakteer payment from unlocking many installs:
//! the buyer pastes this device's id into the support message, a verifier that
//! holds the Trakteer creator key and the Ed25519 private key signs
//! `device_id|order_id|expires_at`, and this crate only ever holds the public
//! key that verifies that signature. The signature is re-checked on every read,
//! so editing `subscription.db` by hand, or copying it to another install,
//! drops that install back to `free`.
//!
//! Nothing in the client can mint a claim: the private key never leaves the
//! verifier, and the Trakteer key is no longer compiled into the binary.

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub mod trakteer;

pub const PRICE_IDR: i64 = 40_000;
pub const PASS_UNIT_IDR: i64 = 5_000;
pub const PASS_UNITS: i64 = 8;
pub const PERIOD_DAYS: i64 = 30;
pub const CHECKOUT_URL: &str = "https://trakteer.id/exelyn_books/tip?quantity=8";
pub const FREE_VOICE_CALLS_PER_DAY: i64 = 3;
pub const TIER_FREE: &str = "free";
pub const TIER_PRO: &str = "pro";

/// Rotating this label is how a key rotation shows up in logs and status.
pub const CLAIM_KEY_ID: &str = "axo-claim-1";

const DAY: i64 = 86_400;

/// The verifier's public key. A release build pins it with
/// `AXO_CLAIM_PUBLIC_KEY=<hex>`; a runtime variable wins so a self-hosted
/// verifier can be wired without a rebuild. A public key is safe to ship —
/// without the private half it cannot sign a claim.
pub fn configured_claim_key() -> Option<VerifyingKey> {
    let raw = std::env::var("AXO_CLAIM_PUBLIC_KEY")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| option_env!("AXO_CLAIM_PUBLIC_KEY").map(str::to_string))?;
    parse_public_key(&raw).ok()
}

pub fn parse_public_key(hex: &str) -> Result<VerifyingKey> {
    let bytes = decode_hex(hex)?;
    let array: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("an Ed25519 public key is 32 bytes"))?;
    VerifyingKey::from_bytes(&array).context("not a valid Ed25519 public key")
}

fn decode_hex(value: &str) -> Result<Vec<u8>> {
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

/// The exact bytes the verifier signs.
pub fn claim_payload(device_id: &str, order_id: &str, expires_at: i64) -> String {
    format!("{device_id}|{order_id}|{expires_at}")
}

/// What the verifier hands back after a settled Trakteer support.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claim {
    pub device_id: String,
    pub order_id: String,
    pub expires_at: i64,
    #[serde(default)]
    pub amount_idr: i64,
    #[serde(default)]
    pub supporter_email: Option<String>,
    /// Hex Ed25519 signature over [`claim_payload`].
    pub signature: String,
    #[serde(default)]
    pub key_id: String,
}

/// Checks a claim against the pinned key before any of it is trusted.
pub fn verify_claim(
    claim: &Claim,
    key: &VerifyingKey,
    device_id: &str,
    now: i64,
) -> Result<(), ClaimError> {
    if claim.device_id != device_id {
        return Err(ClaimError::InvalidClaim(
            "this pass was issued to another device".into(),
        ));
    }
    if claim.order_id.trim().is_empty() {
        return Err(ClaimError::InvalidClaim(
            "the claim carries no order id".into(),
        ));
    }
    if claim.expires_at <= now {
        return Err(ClaimError::InvalidClaim(
            "this pass has already expired".into(),
        ));
    }
    let bytes = decode_hex(&claim.signature)
        .map_err(|error| ClaimError::InvalidClaim(format!("bad signature: {error:#}")))?;
    let signature = Signature::from_slice(&bytes)
        .map_err(|_| ClaimError::InvalidClaim("bad signature length".into()))?;
    let payload = claim_payload(&claim.device_id, &claim.order_id, claim.expires_at);
    key.verify(payload.as_bytes(), &signature)
        .map_err(|_| ClaimError::InvalidClaim("the claim signature does not verify".into()))
}

#[derive(Debug, Clone, Serialize)]
pub struct Price {
    pub amount_idr: i64,
    pub unit_idr: i64,
    pub units: i64,
    pub period_days: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Quotas {
    /// `None` means unlimited.
    pub voice_calls_per_day: Option<i64>,
    pub voice_calls_today: i64,
    pub voice_calls_remaining: Option<i64>,
    pub background_autopilot: bool,
    pub briefing_calls: bool,
    pub docvault: bool,
    pub priority_updates: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub tier: String,
    pub device_id: String,
    pub order_id: Option<String>,
    pub expires_at: Option<i64>,
    pub days_remaining: i64,
    pub checkout_url: String,
    /// False when this build has no pinned verifier key, so the UI can say why
    /// activation is unavailable instead of failing silently.
    pub verifier_ready: bool,
    pub price: Price,
    pub quotas: Quotas,
}

impl Status {
    pub fn is_pro(&self) -> bool {
        self.tier == TIER_PRO
    }
}

#[derive(Debug)]
pub enum ClaimError {
    AlreadyClaimedByAnotherDevice,
    AmountTooLow { paid_idr: i64 },
    InvalidClaim(String),
    VerifierNotConfigured,
    Storage(String),
}

impl std::fmt::Display for ClaimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyClaimedByAnotherDevice => write!(
                f,
                "this Trakteer order is already bound to another device"
            ),
            Self::AmountTooLow { paid_idr } => write!(
                f,
                "the support is Rp {paid_idr}, Axo Pass needs Rp {PRICE_IDR}"
            ),
            Self::InvalidClaim(reason) => write!(f, "{reason}"),
            Self::VerifierNotConfigured => write!(
                f,
                "this build has no claim verifier key; set AXO_CLAIM_PUBLIC_KEY"
            ),
            Self::Storage(message) => write!(f, "cannot read the subscription store: {message}"),
        }
    }
}

impl std::error::Error for ClaimError {}

#[derive(Debug)]
pub enum VoiceGate {
    Allowed {
        tier: String,
        remaining: Option<i64>,
    },
    Exhausted {
        limit: i64,
        used: i64,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaimOutcome {
    pub status: Status,
    pub renewed: bool,
}

/// The signed-in Axo account, kept beside the device row. The session token is
/// only ever sent back to the verifier that minted it, so a copied
/// `subscription.db` still cannot read or change the account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    pub email: String,
    pub session_token: String,
    pub devices_active: i64,
    pub devices_max: i64,
    pub created_at: i64,
}

struct Inner {
    conn: Connection,
    device_id: String,
    claim_key: Option<VerifyingKey>,
}

pub struct Billing {
    inner: Mutex<Inner>,
}

impl Billing {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let conn = Connection::open(path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        Self::from_connection(conn, configured_claim_key())
    }

    #[cfg(test)]
    pub fn in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?, None)
    }

    /// A throwaway store pinned to `key`, for tests and for the verifier's own
    /// round-trip checks.
    pub fn in_memory_with_key(key: VerifyingKey) -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?, Some(key))
    }

    pub fn open_with_key(path: &Path, key: VerifyingKey) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::from_connection(conn, Some(key))
    }

    fn from_connection(conn: Connection, claim_key: Option<VerifyingKey>) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS device (
               id INTEGER PRIMARY KEY CHECK (id = 1),
               device_id TEXT NOT NULL,
               created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS subscription (
               id INTEGER PRIMARY KEY CHECK (id = 1),
               order_id TEXT NOT NULL,
               device_id TEXT NOT NULL,
               amount_idr INTEGER NOT NULL,
               activated_at INTEGER NOT NULL,
               expires_at INTEGER NOT NULL,
               signature TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS claimed_orders (
               order_id TEXT PRIMARY KEY,
               device_id TEXT NOT NULL,
               supporter_email TEXT,
               amount_idr INTEGER NOT NULL,
               claimed_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS voice_usage (
               day TEXT PRIMARY KEY,
               calls INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS account (
               id INTEGER PRIMARY KEY CHECK (id = 1),
               name TEXT NOT NULL,
               email TEXT NOT NULL,
               session_token TEXT NOT NULL,
               devices_active INTEGER NOT NULL,
               devices_max INTEGER NOT NULL,
               created_at INTEGER NOT NULL
             );",
        )?;
        // Stores written by the HMAC build kept a local signing secret; the
        // client no longer holds one, so the column goes away.
        drop_column(&conn, "device", "secret");

        let existing: Option<String> = conn
            .query_row("SELECT device_id FROM device WHERE id = 1", [], |row| row.get(0))
            .optional()?;
        let device_id = match existing {
            Some(value) => value,
            None => {
                let device_id = new_device_id();
                conn.execute(
                    "INSERT INTO device (id, device_id, created_at) VALUES (1, ?1, ?2)",
                    params![device_id, now()],
                )?;
                device_id
            }
        };
        Ok(Self {
            inner: Mutex::new(Inner {
                conn,
                device_id,
                claim_key,
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn device_id(&self) -> String {
        self.lock().device_id.clone()
    }

    pub fn verifier_ready(&self) -> bool {
        self.lock().claim_key.is_some()
    }

    pub fn status(&self) -> Result<Status> {
        let inner = self.lock();
        let now = now();
        let row: Option<(String, String, i64, i64, String)> = inner
            .conn
            .query_row(
                "SELECT order_id, device_id, amount_idr, expires_at, signature
                 FROM subscription WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;

        let mut order_id = None;
        let mut expires_at = None;
        if let Some((order, device, amount, expires, signature)) = row {
            let claim = Claim {
                device_id: device,
                order_id: order.clone(),
                expires_at: expires,
                amount_idr: amount,
                supporter_email: None,
                signature,
                key_id: CLAIM_KEY_ID.to_string(),
            };
            // A row edited by hand, or copied from another install, fails here.
            let genuine = inner.claim_key.as_ref().is_some_and(|key| {
                verify_claim(&claim, key, &inner.device_id, now).is_ok() && amount >= PRICE_IDR
            });
            if genuine {
                order_id = Some(order);
                expires_at = Some(expires);
            }
        }

        let tier = if expires_at.is_some() { TIER_PRO } else { TIER_FREE };
        let used = today_voice_calls(&inner.conn)?;
        let days_remaining = expires_at
            .map(|expires| ((expires - now) + DAY - 1).div_euclid(DAY).max(0))
            .unwrap_or(0);
        let pro = tier == TIER_PRO;

        Ok(Status {
            tier: tier.to_string(),
            device_id: inner.device_id.clone(),
            order_id,
            expires_at,
            days_remaining,
            checkout_url: CHECKOUT_URL.to_string(),
            verifier_ready: inner.claim_key.is_some(),
            price: Price {
                amount_idr: PRICE_IDR,
                unit_idr: PASS_UNIT_IDR,
                units: PASS_UNITS,
                period_days: PERIOD_DAYS,
            },
            quotas: Quotas {
                voice_calls_per_day: if pro { None } else { Some(FREE_VOICE_CALLS_PER_DAY) },
                voice_calls_today: used,
                voice_calls_remaining: if pro {
                    None
                } else {
                    Some((FREE_VOICE_CALLS_PER_DAY - used).max(0))
                },
                background_autopilot: pro,
                briefing_calls: pro,
                docvault: pro,
                priority_updates: pro,
            },
        })
    }

    /// Stores a claim the verifier signed. The signature is kept verbatim and
    /// re-checked by [`Billing::status`], so a hand-edited row is worthless.
    pub fn apply_claim(&self, claim: &Claim) -> Result<ClaimOutcome, ClaimError> {
        let inner = self.lock();
        let key = inner
            .claim_key
            .as_ref()
            .ok_or(ClaimError::VerifierNotConfigured)?;
        verify_claim(claim, key, &inner.device_id, now())?;
        if claim.amount_idr < PRICE_IDR {
            return Err(ClaimError::AmountTooLow {
                paid_idr: claim.amount_idr,
            });
        }

        let device = inner.device_id.clone();
        let order = claim.order_id.trim().to_string();
        let owner: Option<String> = inner
            .conn
            .query_row(
                "SELECT device_id FROM claimed_orders WHERE order_id = ?1",
                params![order],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| ClaimError::Storage(error.to_string()))?;
        if let Some(owner) = owner {
            if owner != device {
                return Err(ClaimError::AlreadyClaimedByAnotherDevice);
            }
        }

        let stamp = now();
        let current_expiry: Option<i64> = inner
            .conn
            .query_row("SELECT expires_at FROM subscription WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| ClaimError::Storage(error.to_string()))?;
        inner
            .conn
            .execute(
                "INSERT INTO subscription (id, order_id, device_id, amount_idr, activated_at, expires_at, signature)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET
                   order_id = excluded.order_id,
                   device_id = excluded.device_id,
                   amount_idr = excluded.amount_idr,
                   activated_at = excluded.activated_at,
                   expires_at = excluded.expires_at,
                   signature = excluded.signature",
                params![order, device, claim.amount_idr, stamp, claim.expires_at, claim.signature],
            )
            .map_err(|error| ClaimError::Storage(error.to_string()))?;
        inner
            .conn
            .execute(
                "INSERT INTO claimed_orders (order_id, device_id, supporter_email, amount_idr, claimed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(order_id) DO NOTHING",
                params![order, device, claim.supporter_email, claim.amount_idr, stamp],
            )
            .map_err(|error| ClaimError::Storage(error.to_string()))?;

        let renewed = current_expiry.is_some_and(|previous| previous > stamp);
        drop(inner);
        let status = self
            .status()
            .map_err(|error| ClaimError::Storage(format!("{error:#}")))?;
        Ok(ClaimOutcome { status, renewed })
    }

    /// Counts one call against the free daily allowance. Pro never blocks.
    pub fn begin_voice_call(&self) -> Result<VoiceGate> {
        let status = self.status()?;
        let inner = self.lock();
        let used = today_voice_calls(&inner.conn)?;
        if status.is_pro() {
            bump_voice_calls(&inner.conn, used)?;
            return Ok(VoiceGate::Allowed {
                tier: status.tier,
                remaining: None,
            });
        }
        if used >= FREE_VOICE_CALLS_PER_DAY {
            return Ok(VoiceGate::Exhausted {
                limit: FREE_VOICE_CALLS_PER_DAY,
                used,
            });
        }
        let next = used + 1;
        bump_voice_calls(&inner.conn, used)?;
        Ok(VoiceGate::Allowed {
            tier: status.tier,
            remaining: Some((FREE_VOICE_CALLS_PER_DAY - next).max(0)),
        })
    }

    pub fn account(&self) -> Result<Option<Account>> {
        let inner = self.lock();
        let row = inner
            .conn
            .query_row(
                "SELECT name, email, session_token, devices_active, devices_max, created_at
                 FROM account WHERE id = 1",
                [],
                |row| {
                    Ok(Account {
                        name: row.get(0)?,
                        email: row.get(1)?,
                        session_token: row.get(2)?,
                        devices_active: row.get(3)?,
                        devices_max: row.get(4)?,
                        created_at: row.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn set_account(&self, account: &Account) -> Result<()> {
        let inner = self.lock();
        inner.conn.execute(
            "INSERT INTO account (id, name, email, session_token, devices_active, devices_max, created_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               email = excluded.email,
               session_token = excluded.session_token,
               devices_active = excluded.devices_active,
               devices_max = excluded.devices_max,
               created_at = excluded.created_at",
            params![
                account.name,
                account.email,
                account.session_token,
                account.devices_active,
                account.devices_max,
                account.created_at
            ],
        )?;
        Ok(())
    }

    /// Signing out drops the session and the local certificate together, so the
    /// next launch lands on the auth gate and this device reads as free.
    pub fn clear_account(&self) -> Result<()> {
        {
            let inner = self.lock();
            inner.conn.execute("DELETE FROM account", [])?;
        }
        self.clear_subscription()
    }

    /// Used by the tests and by a manual reset from Settings.
    pub fn clear_subscription(&self) -> Result<()> {
        let inner = self.lock();
        inner.conn.execute("DELETE FROM subscription", [])?;
        Ok(())
    }
}

fn drop_column(conn: &Connection, table: &str, column: &str) {
    let present: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1"),
            params![column],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if present > 0 {
        let _ = conn.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {column};"));
    }
}

fn today_voice_calls(conn: &Connection) -> Result<i64> {
    let count: Option<i64> = conn
        .query_row(
            "SELECT calls FROM voice_usage WHERE day = ?1",
            params![today_key()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(count.unwrap_or(0))
}

fn bump_voice_calls(conn: &Connection, current: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO voice_usage (day, calls) VALUES (?1, ?2)
         ON CONFLICT(day) DO UPDATE SET calls = ?2",
        params![today_key(), current + 1],
    )?;
    Ok(())
}

fn today_key() -> String {
    let seconds = now();
    // Days are counted in UTC so the allowance never resets mid-conversation.
    let days = seconds.div_euclid(DAY);
    format!("{days}")
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

pub fn new_device_id() -> String {
    let raw = random_hex();
    format!(
        "AXO-{}-{}",
        raw[0..4].to_uppercase(),
        raw[4..8].to_uppercase()
    )
}

fn random_hex() -> String {
    let mut out = String::with_capacity(32);
    while out.len() < 32 {
        out.push_str(&uuid::Uuid::new_v4().simple().to_string());
    }
    out.truncate(32);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn issuer() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn claim_for(signing: &SigningKey, device: &str, order: &str, expires: i64) -> Claim {
        let payload = claim_payload(device, order, expires);
        Claim {
            device_id: device.to_string(),
            order_id: order.to_string(),
            expires_at: expires,
            amount_idr: PRICE_IDR,
            supporter_email: Some("buyer@mail.com".into()),
            signature: hex(&signing.sign(payload.as_bytes()).to_bytes()),
            key_id: CLAIM_KEY_ID.to_string(),
        }
    }

    fn billing() -> Billing {
        Billing::in_memory_with_key(issuer().verifying_key()).unwrap()
    }

    #[test]
    fn device_id_is_short_and_copyable() {
        let id = new_device_id();
        assert!(id.starts_with("AXO-"));
        assert_eq!(id.len(), 13);
        assert_eq!(id.matches('-').count(), 2);
    }

    #[test]
    fn an_account_round_trips_and_signing_out_revokes_pro() {
        let billing = billing();
        let device = billing.device_id();
        let claim = claim_for(&issuer(), &device, "TRK-ACC-1", now() + 30 * DAY);
        billing.apply_claim(&claim).unwrap();

        let account = Account {
            name: "Rina".into(),
            email: "rina@example.com".into(),
            session_token: "a".repeat(64),
            devices_active: 2,
            devices_max: 2,
            created_at: now(),
        };
        billing.set_account(&account).unwrap();
        let stored = billing.account().unwrap().expect("account is stored");
        assert_eq!(stored.email, "rina@example.com");
        assert_eq!(stored.devices_active, 2);
        assert_eq!(billing.status().unwrap().tier, TIER_PRO);

        billing.clear_account().unwrap();
        assert!(billing.account().unwrap().is_none());
        assert_eq!(billing.status().unwrap().tier, TIER_FREE);
    }

    #[test]
    fn a_signed_claim_activates_thirty_days() {
        let billing = billing();
        let device = billing.device_id();
        let claim = claim_for(&issuer(), &device, "TRK-1", now() + 30 * DAY);
        let outcome = billing.apply_claim(&claim).unwrap();
        assert_eq!(outcome.status.tier, TIER_PRO);
        assert_eq!(outcome.status.days_remaining, 30);
        assert!(outcome.status.quotas.voice_calls_per_day.is_none());
        assert!(outcome.status.verifier_ready);
    }

    #[test]
    fn a_claim_for_another_device_is_refused() {
        let billing = billing();
        let claim = claim_for(&issuer(), "AXO-1111-2222", "TRK-1", now() + DAY);
        assert!(matches!(
            billing.apply_claim(&claim).unwrap_err(),
            ClaimError::InvalidClaim(_)
        ));
    }

    #[test]
    fn a_claim_signed_by_another_key_is_refused() {
        let billing = billing();
        let device = billing.device_id();
        let rogue = SigningKey::from_bytes(&[9u8; 32]);
        let claim = claim_for(&rogue, &device, "TRK-1", now() + DAY);
        assert!(matches!(
            billing.apply_claim(&claim).unwrap_err(),
            ClaimError::InvalidClaim(_)
        ));
    }

    #[test]
    fn an_expired_claim_is_refused() {
        let billing = billing();
        let device = billing.device_id();
        let claim = claim_for(&issuer(), &device, "TRK-1", now() - 1);
        assert!(matches!(
            billing.apply_claim(&claim).unwrap_err(),
            ClaimError::InvalidClaim(_)
        ));
    }

    #[test]
    fn an_underpaid_claim_is_refused() {
        let billing = billing();
        let device = billing.device_id();
        let mut claim = claim_for(&issuer(), &device, "TRK-1", now() + DAY);
        claim.amount_idr = 10_000;
        assert!(matches!(
            billing.apply_claim(&claim).unwrap_err(),
            ClaimError::AmountTooLow { .. }
        ));
    }

    #[test]
    fn a_build_without_a_pinned_key_stays_free() {
        let billing = Billing::in_memory().unwrap();
        let device = billing.device_id();
        let claim = claim_for(&issuer(), &device, "TRK-1", now() + DAY);
        assert!(matches!(
            billing.apply_claim(&claim).unwrap_err(),
            ClaimError::VerifierNotConfigured
        ));
        let status = billing.status().unwrap();
        assert_eq!(status.tier, TIER_FREE);
        assert!(!status.verifier_ready);
    }

    #[test]
    fn a_tampered_row_falls_back_to_free() {
        let billing = billing();
        let device = billing.device_id();
        let claim = claim_for(&issuer(), &device, "TRK-1", now() + 30 * DAY);
        billing.apply_claim(&claim).unwrap();
        {
            let inner = billing.lock();
            inner
                .conn
                .execute(
                    "UPDATE subscription SET expires_at = expires_at + 900000 WHERE id = 1",
                    [],
                )
                .unwrap();
        }
        assert_eq!(billing.status().unwrap().tier, TIER_FREE);
    }

    #[test]
    fn a_subscription_copied_from_another_device_stays_free() {
        let billing = billing();
        let device = billing.device_id();
        let claim = claim_for(&issuer(), &device, "TRK-1", now() + 30 * DAY);
        billing.apply_claim(&claim).unwrap();
        {
            let inner = billing.lock();
            // What copying subscription.db to a second install looks like.
            inner
                .conn
                .execute(
                    "UPDATE subscription SET device_id = 'AXO-0000-0000' WHERE id = 1",
                    [],
                )
                .unwrap();
        }
        assert_eq!(billing.status().unwrap().tier, TIER_FREE);
    }

    #[test]
    fn an_order_bound_elsewhere_is_refused() {
        let billing = billing();
        let device = billing.device_id();
        let claim = claim_for(&issuer(), &device, "TRK-1", now() + 30 * DAY);
        billing.apply_claim(&claim).unwrap();
        {
            let inner = billing.lock();
            inner
                .conn
                .execute(
                    "UPDATE claimed_orders SET device_id = 'AXO-9999-9999' WHERE order_id = 'TRK-1'",
                    [],
                )
                .unwrap();
        }
        assert!(matches!(
            billing.apply_claim(&claim).unwrap_err(),
            ClaimError::AlreadyClaimedByAnotherDevice
        ));
    }

    #[test]
    fn free_tier_allows_three_calls_a_day() {
        let billing = Billing::in_memory().unwrap();
        for _ in 0..3 {
            assert!(matches!(
                billing.begin_voice_call().unwrap(),
                VoiceGate::Allowed { .. }
            ));
        }
        assert!(matches!(
            billing.begin_voice_call().unwrap(),
            VoiceGate::Exhausted { limit: 3, used: 3 }
        ));
    }

    #[test]
    fn pro_is_never_limited() {
        let billing = billing();
        let device = billing.device_id();
        billing
            .apply_claim(&claim_for(&issuer(), &device, "TRK-1", now() + 30 * DAY))
            .unwrap();
        for _ in 0..10 {
            assert!(matches!(
                billing.begin_voice_call().unwrap(),
                VoiceGate::Allowed { remaining: None, .. }
            ));
        }
    }

    #[test]
    fn the_claim_payload_is_pipe_delimited() {
        assert_eq!(claim_payload("AXO-1", "TRK-1", 100), "AXO-1|TRK-1|100");
    }

    #[test]
    fn a_public_key_round_trips_through_hex() {
        let encoded = hex(&issuer().verifying_key().to_bytes());
        assert_eq!(parse_public_key(&encoded).unwrap(), issuer().verifying_key());
        assert!(parse_public_key("not-hex").is_err());
        assert!(parse_public_key(&encoded[..62]).is_err());
    }
}
