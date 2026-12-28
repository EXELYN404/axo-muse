//! Trakteer support lookups.
//!
//! The public endpoint only ever returns supporters of the configured creator,
//! so the payload is parsed defensively: the exact field set is not part of a
//! stable contract, and a renamed key must not break activation.
//!
//! Trakteer pages its list and caps `limit` at 25, so a buyer whose support is
//! older than the newest 25 rows would never be found by a single request. The
//! search walks pages until it finds a match, the feed ends, or it has read the
//! newest [`MAX_PAGES`] pages ([`PAGE_SIZE`] rows each).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const ENDPOINT: &str = "https://api.trakteer.id/v1/public/supports";

/// Trakteer rejects anything above 25 with `Limit harus > 0 dan <= 25`.
pub const PAGE_SIZE: u32 = 25;
/// Five pages cover the newest 125 transactions, which is far more than a
/// month of Axo Pass sales.
pub const MAX_PAGES: u32 = 5;

/// The creator key is a deployment secret: it is read from the environment and
/// never compiled into the binary, so a release build cannot leak it.
pub fn api_key() -> Result<String> {
    match std::env::var("TRAKTEER_API_KEY") {
        Ok(value) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        _ => anyhow::bail!(
            "TRAKTEER_API_KEY is not set; the claim verifier needs the creator key"
        ),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Support {
    pub id: String,
    pub order_id: Option<String>,
    #[serde(alias = "supporter_email")]
    pub email: Option<String>,
    #[serde(alias = "supporter_message")]
    pub message: Option<String>,
    pub quantity: Option<i64>,
    #[serde(alias = "price")]
    pub unit_price: Option<i64>,
    pub total: Option<i64>,
    pub status: Option<String>,
    pub created_at: Option<String>,
}

impl Support {
    /// What the supporter actually paid, in rupiah.
    pub fn amount_idr(&self) -> i64 {
        if let Some(total) = self.total.filter(|value| *value > 0) {
            return total;
        }
        match (self.quantity, self.unit_price) {
            (Some(quantity), Some(price)) => quantity * price,
            (_, Some(price)) => price,
            _ => 0,
        }
    }

    /// A buyer can paste the order id, the email, or the device id they typed in
    /// the support message; all three land here.
    pub fn matches(&self, query: &str) -> bool {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return false;
        }
        let in_order = self
            .order_id
            .as_deref()
            .is_some_and(|value| value.to_lowercase() == needle);
        let in_email = self
            .email
            .as_deref()
            .is_some_and(|value| value.to_lowercase() == needle);
        let in_message = self
            .message
            .as_deref()
            .is_some_and(|value| value.to_lowercase().contains(&needle));
        in_order || in_email || in_message
    }

    /// True when the support message carries this device id, which is what binds
    /// one payment to one installation.
    pub fn binds_device(&self, device_id: &str) -> bool {
        let wanted = normalize(device_id);
        if wanted.is_empty() {
            return false;
        }
        self.message
            .as_deref()
            .is_some_and(|value| normalize(value).contains(&wanted))
    }

    /// Settled supports are the only ones that may unlock a pass.
    pub fn is_settled(&self) -> bool {
        match self.status.as_deref() {
            None => true,
            Some(status) => !matches!(
                status.to_lowercase().as_str(),
                "pending"
                    | "unpaid"
                    | "failed"
                    | "cancel"
                    | "cancelled"
                    | "canceled"
                    | "expired"
                    | "refund"
                    | "refunded"
            ),
        }
    }
}

/// `AXO-8F92-31A4` pasted as `axo 8f92 31a4` still has to match.
pub fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// One page of the newest supports.
pub async fn fetch_page(page: u32) -> Result<Vec<Support>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let response = client
        .get(ENDPOINT)
        .query(&[
            ("limit", PAGE_SIZE.to_string()),
            ("page", page.max(1).to_string()),
        ])
        .header("key", api_key()?)
        .header("accept", "application/json")
        .send()
        .await
        .context("cannot reach Trakteer")?;
    let status = response.status();
    let payload: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        anyhow::bail!("Trakteer answered {status}{}", detail(&payload));
    }
    Ok(parse_supports(&payload))
}

/// What to do after reading one page.
#[derive(Debug)]
pub enum PageStep {
    Found(Support),
    /// The feed ended before the page cap; there is nothing older to read.
    Stop,
    Continue,
}

pub fn page_decision(rows: &[Support], query: &str) -> PageStep {
    if let Some(found) = rows.iter().find(|support| support.matches(query)) {
        return PageStep::Found(found.clone());
    }
    if rows.len() < PAGE_SIZE as usize {
        return PageStep::Stop;
    }
    PageStep::Continue
}

/// Walks the newest pages until the query matches or the cap is reached.
pub async fn find_support(query: &str) -> Result<Option<Support>> {
    for page in 1..=MAX_PAGES {
        let rows = fetch_page(page).await?;
        match page_decision(&rows, query) {
            PageStep::Found(support) => return Ok(Some(support)),
            PageStep::Stop => return Ok(None),
            PageStep::Continue => {}
        }
    }
    Ok(None)
}

/// Trakteer reports validation failures inside the body, which is far more
/// useful in a log than the bare status code.
fn detail(payload: &Value) -> String {
    let message = payload.get("message").and_then(|value| value.as_str());
    let field = payload
        .get("result")
        .and_then(|result| result.as_object())
        .and_then(|map| map.values().next())
        .and_then(|value| value.as_array())
        .and_then(|list| list.first())
        .and_then(|value| value.as_str());
    match (message, field) {
        (Some(message), Some(field)) => format!(": {message} ({field})"),
        (Some(message), None) => format!(": {message}"),
        _ => String::new(),
    }
}

/// Walks the payload for objects that look like a support record, so a wrapper
/// such as `{ "data": [...] }` or a bare array both work.
pub fn parse_supports(payload: &Value) -> Vec<Support> {
    let mut out = Vec::new();
    collect(payload, &mut out);
    out
}

fn collect(value: &Value, out: &mut Vec<Support>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(support) = to_support(map) {
                out.push(support);
            } else {
                for child in map.values() {
                    collect(child, out);
                }
            }
        }
        _ => {}
    }
}

fn to_support(map: &serde_json::Map<String, Value>) -> Option<Support> {
    let has_signal = ["order_id", "supporter_email", "supporter_message"]
        .iter()
        .any(|key| map.contains_key(*key));
    if !has_signal {
        return None;
    }
    let text = |key: &str| {
        map.get(key).and_then(|value| match value {
            Value::String(item) => Some(item.trim().to_string()),
            Value::Number(item) => Some(item.to_string()),
            _ => None,
        })
    };
    let number = |key: &str| {
        map.get(key).and_then(|value| match value {
            Value::Number(item) => item.as_i64(),
            Value::String(item) => item.replace(['.', ',', ' '], "").parse().ok(),
            _ => None,
        })
    };
    Some(Support {
        id: text("id").unwrap_or_default(),
        order_id: text("order_id"),
        email: text("supporter_email").or_else(|| text("email")),
        message: text("supporter_message").or_else(|| text("message")),
        quantity: number("quantity"),
        unit_price: number("price").or_else(|| number("unit_price")),
        total: number("total").or_else(|| number("amount")),
        status: text("status"),
        created_at: text("created_at"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(order: &str) -> Support {
        Support {
            id: order.into(),
            order_id: Some(order.into()),
            ..Default::default()
        }
    }

    fn full_page(prefix: &str) -> Vec<Support> {
        (0..PAGE_SIZE)
            .map(|index| row(&format!("{prefix}-{index}")))
            .collect()
    }

    #[test]
    fn parses_wrapped_payload() {
        let payload = serde_json::json!({
            "status": "success",
            "result": {"data": [{
                "id": "9",
                "order_id": "TRK-1029",
                "supporter_email": "Buyer@Mail.com",
                "supporter_message": "device axo 8f92 31a4",
                "quantity": "8",
                "price": "5.000",
                "total": "40.000"
            }]}
        });
        let supports = parse_supports(&payload);
        assert_eq!(supports.len(), 1);
        assert_eq!(supports[0].amount_idr(), 40_000);
        assert!(supports[0].binds_device("AXO-8F92-31A4"));
        assert!(supports[0].matches("trk-1029"));
        assert!(supports[0].matches("buyer@mail.com"));
    }

    #[test]
    fn falls_back_to_quantity_times_unit_price() {
        let support = Support {
            quantity: Some(8),
            unit_price: Some(5_000),
            ..Default::default()
        };
        assert_eq!(support.amount_idr(), 40_000);
    }

    #[test]
    fn a_different_device_does_not_bind() {
        let support = Support {
            message: Some("AXO-1111-2222".into()),
            ..Default::default()
        };
        assert!(!support.binds_device("AXO-8F92-31A4"));
    }

    #[test]
    fn the_cap_covers_one_hundred_twenty_five_rows() {
        assert_eq!(PAGE_SIZE * MAX_PAGES, 125);
    }

    #[test]
    fn a_full_page_without_the_order_asks_for_the_next_one() {
        let rows = full_page("TRK");
        assert!(matches!(page_decision(&rows, "TRK-404"), PageStep::Continue));
    }

    #[test]
    fn a_match_ends_the_walk() {
        let rows = full_page("TRK");
        assert!(matches!(page_decision(&rows, "TRK-7"), PageStep::Found(_)));
    }

    #[test]
    fn a_short_page_ends_the_walk() {
        let rows = vec![row("TRK-1"), row("TRK-2")];
        assert!(matches!(page_decision(&rows, "TRK-404"), PageStep::Stop));
    }

    #[test]
    fn unsettled_supports_are_flagged() {
        let mut support = row("TRK-1");
        support.status = Some("pending".into());
        assert!(!support.is_settled());
        support.status = Some("success".into());
        assert!(support.is_settled());
        support.status = None;
        assert!(support.is_settled());
    }
}
