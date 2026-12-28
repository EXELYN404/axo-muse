//! Trakteer support lookups.
//!
//! The public endpoint only ever returns supporters of the configured creator,
//! so the payload is parsed defensively: the exact field set is not part of a
//! stable contract, and a renamed key must not break activation.

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;

const ENDPOINT: &str = "https://api.trakteer.id/v1/public/supports";
const DEFAULT_KEY: &str = "REDACTED_TRAKTEER_CREATOR_KEY";

/// The key is read from the environment first so a release build can rotate it
/// without a code change. It is only ever sent to Trakteer, never to the UI.
pub fn api_key() -> String {
    std::env::var("TRAKTEER_API_KEY")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_KEY.to_string())
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Support {
    pub id: String,
    pub order_id: Option<String>,
    pub email: Option<String>,
    pub message: Option<String>,
    pub quantity: Option<i64>,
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
}

/// `AXO-8F92-31A4` pasted as `axo 8f92 31a4` still has to match.
pub fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Trakteer caps `limit` at 25, so anything larger is clamped instead of
/// failing validation.
pub async fn fetch_supports(limit: u32) -> Result<Vec<Support>> {
    let limit = limit.clamp(1, 25);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let response = client
        .get(ENDPOINT)
        .query(&[("limit", limit.to_string())])
        .header("key", api_key())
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

    #[test]
    fn parses_wrapped_payload() {
        let payload = serde_json::json!({
            "data": [{
                "id": "9",
                "order_id": "TRK-1029",
                "supporter_email": "Buyer@Mail.com",
                "supporter_message": "device axo 8f92 31a4",
                "quantity": "8",
                "price": "5.000",
                "total": "40.000"
            }]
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
}
