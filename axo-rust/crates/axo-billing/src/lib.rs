//! Axo Pass: device binding, Trakteer verification, and quota enforcement.
//!
//! Three layers keep a single Trakteer payment from unlocking many installs:
//! the buyer pastes this device's id into the support message, the server only
//! accepts an order whose message carries that id and that nobody else claimed,
//! and the activated row is signed with an HMAC that is re-checked on every
//! read. Editing `subscription.db` by hand invalidates the signature and drops
//! the install back to `free`.

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use hmac::{Hmac, Mac};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::Sha256;

pub mod trakteer;

type HmacSha256 = Hmac<Sha256>;

pub const PRICE_IDR: i64 = 40_000;
pub const PASS_UNIT_IDR: i64 = 5_000;
pub const PASS_UNITS: i64 = 8;
pub const PERIOD_DAYS: i64 = 30;
pub const CHECKOUT_URL: &str = "https://trakteer.id/exelyn_books/tip?quantity=8";
pub const FREE_VOICE_CALLS_PER_DAY: i64 = 3;
pub const TIER_FREE: &str = "free";
pub const TIER_PRO: &str = "pro";

const DAY: i64 = 86_400;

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
    DeviceNotBound,
    AmountTooLow { paid_idr: i64 },
    NotPaid { status: String },
    Storage(String),
}

impl std::fmt::Display for ClaimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyClaimedByAnotherDevice => write!(
                f,
                "this Trakteer order is already bound to another device"
            ),
            Self::DeviceNotBound => write!(
                f,
                "paste this device id into the Trakteer support message, then verify again"
            ),
            Self::AmountTooLow { paid_idr } => write!(
                f,
                "the support is Rp {paid_idr}, Axo Pass needs Rp {PRICE_IDR}"
            ),
            Self::NotPaid { status } => write!(f, "this support is not settled yet ({status})"),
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

struct Inner {
    conn: Connection,
    device_id: String,
    secret: String,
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
        Self::from_connection(conn)
    }

    #[cfg(test)]
    pub fn in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS device (
               id INTEGER PRIMARY KEY CHECK (id = 1),
               device_id TEXT NOT NULL,
               secret TEXT NOT NULL,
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
             );",
        )?;

        let existing: Option<(String, String)> = conn
            .query_row("SELECT device_id, secret FROM device WHERE id = 1", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let (device_id, secret) = match existing {
            Some(pair) => pair,
            None => {
                let device_id = new_device_id();
                let secret = std::env::var("AXO_INTERNAL_SECRET")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| value.len() >= 16)
                    .unwrap_or_else(random_hex);
                conn.execute(
                    "INSERT INTO device (id, device_id, secret, created_at) VALUES (1, ?1, ?2, ?3)",
                    params![device_id, secret, now()],
                )?;
                (device_id, secret)
            }
        };

        Ok(Self {
            inner: Mutex::new(Inner {
                conn,
                device_id,
                secret,
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn device_id(&self) -> String {
        self.lock().device_id.clone()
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
            // A row edited by hand, or copied from another install, fails here.
            let expected = sign(&inner.secret, &inner.device_id, &order, expires);
            let genuine = device == inner.device_id
                && amount >= PRICE_IDR
                && expires > now
                && constant_eq(&signature, &expected);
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

    /// Activates (or renews) Axo Pass from a verified Trakteer support.
    pub fn claim(
        &self,
        support: &trakteer::Support,
        query: &str,
    ) -> Result<ClaimOutcome, ClaimError> {
        let inner = self.lock();
        let device = inner.device_id.clone();
        let order = order_key(support, query);

        let paid = support.amount_idr();
        if paid < PRICE_IDR {
            return Err(ClaimError::AmountTooLow { paid_idr: paid });
        }
        if let Some(status) = support.status.as_deref() {
            let lowered = status.to_lowercase();
            if matches!(
                lowered.as_str(),
                "pending" | "unpaid" | "failed" | "cancel" | "cancelled" | "canceled"
                    | "expired" | "refund" | "refunded"
            ) {
                return Err(ClaimError::NotPaid {
                    status: status.to_string(),
                });
            }
        }
        if !support.binds_device(&device) {
            return Err(ClaimError::DeviceNotBound);
        }

        let claimed_by: Option<String> = inner
            .conn
            .query_row(
                "SELECT device_id FROM claimed_orders WHERE order_id = ?1",
                params![order],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| ClaimError::Storage(error.to_string()))?;
        if let Some(owner) = claimed_by {
            if owner != device {
                return Err(ClaimError::AlreadyClaimedByAnotherDevice);
            }
        }

        let now = now();
        let current_expiry: Option<i64> = inner
            .conn
            .query_row("SELECT expires_at FROM subscription WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| ClaimError::Storage(error.to_string()))?;
        // Renewing before the pass runs out adds to what is left.
        let base = current_expiry.filter(|expires| *expires > now).unwrap_or(now);
        let expires = base + PERIOD_DAYS * DAY;
        let signature = sign(&inner.secret, &device, &order, expires);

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
                params![order, device, paid, now, expires, signature],
            )
            .map_err(|error| ClaimError::Storage(error.to_string()))?;
        inner
            .conn
            .execute(
                "INSERT INTO claimed_orders (order_id, device_id, supporter_email, amount_idr, claimed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(order_id) DO NOTHING",
                params![order, device, support.email, paid, now],
            )
            .map_err(|error| ClaimError::Storage(error.to_string()))?;

        let renewed = current_expiry.is_some_and(|previous| previous > now);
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

    /// Used by the tests and by a manual reset from Settings.
    pub fn clear_subscription(&self) -> Result<()> {
        let inner = self.lock();
        inner.conn.execute("DELETE FROM subscription", [])?;
        Ok(())
    }
}

fn order_key(support: &trakteer::Support, query: &str) -> String {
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

pub fn sign(secret: &str, device_id: &str, order_id: &str, expires_at: i64) -> String {
    let payload = format!("{device_id}|{order_id}|{expires_at}");
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac accepts any key");
    mac.update(payload.as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn constant_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.bytes()
        .zip(right.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trakteer::Support;

    fn support(device: &str, total: i64) -> Support {
        Support {
            id: "77".into(),
            order_id: Some("TRK-1".into()),
            email: Some("buyer@mail.com".into()),
            message: Some(format!("Axo Pass {device}")),
            quantity: Some(8),
            unit_price: Some(PASS_UNIT_IDR),
            total: Some(total),
            status: Some("success".into()),
            created_at: None,
        }
    }

    #[test]
    fn device_id_is_short_and_copyable() {
        let id = new_device_id();
        assert!(id.starts_with("AXO-"));
        assert_eq!(id.len(), 13);
        assert_eq!(id.matches('-').count(), 2);
    }

    #[test]
    fn claim_activates_thirty_days() {
        let billing = Billing::in_memory().unwrap();
        let device = billing.device_id();
        let outcome = billing.claim(&support(&device, PRICE_IDR), "TRK-1").unwrap();
        assert_eq!(outcome.status.tier, TIER_PRO);
        assert_eq!(outcome.status.days_remaining, 30);
        assert!(outcome.status.quotas.voice_calls_per_day.is_none());
    }

    #[test]
    fn claim_rejects_a_support_without_the_device_id() {
        let billing = Billing::in_memory().unwrap();
        let error = billing
            .claim(&support("AXO-1111-2222", PRICE_IDR), "TRK-1")
            .unwrap_err();
        assert!(matches!(error, ClaimError::DeviceNotBound));
    }

    #[test]
    fn claim_rejects_underpayment() {
        let billing = Billing::in_memory().unwrap();
        let device = billing.device_id();
        let error = billing
            .claim(&support(&device, 10_000), "TRK-1")
            .unwrap_err();
        assert!(matches!(error, ClaimError::AmountTooLow { .. }));
    }

    #[test]
    fn a_tampered_row_falls_back_to_free() {
        let billing = Billing::in_memory().unwrap();
        let device = billing.device_id();
        billing.claim(&support(&device, PRICE_IDR), "TRK-1").unwrap();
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
        let status = billing.status().unwrap();
        assert_eq!(status.tier, TIER_FREE);
        assert!(status.expires_at.is_none());
    }

    #[test]
    fn a_subscription_copied_from_another_device_stays_free() {
        let billing = Billing::in_memory().unwrap();
        let device = billing.device_id();
        billing.claim(&support(&device, PRICE_IDR), "TRK-1").unwrap();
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
        let billing = Billing::in_memory().unwrap();
        let device = billing.device_id();
        billing.claim(&support(&device, PRICE_IDR), "TRK-1").unwrap();
        for _ in 0..10 {
            assert!(matches!(
                billing.begin_voice_call().unwrap(),
                VoiceGate::Allowed { remaining: None, .. }
            ));
        }
    }

    #[test]
    fn an_order_claimed_elsewhere_is_refused() {
        let billing = Billing::in_memory().unwrap();
        let device = billing.device_id();
        billing.claim(&support(&device, PRICE_IDR), "TRK-1").unwrap();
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
        let error = billing
            .claim(&support(&device, PRICE_IDR), "TRK-1")
            .unwrap_err();
        assert!(matches!(error, ClaimError::AlreadyClaimedByAnotherDevice));
    }

    #[test]
    fn signature_is_stable_and_secret_bound() {
        let a = sign("secret-a", "AXO-1", "TRK-1", 100);
        let b = sign("secret-a", "AXO-1", "TRK-1", 100);
        let c = sign("secret-b", "AXO-1", "TRK-1", 100);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 64);
    }
}
