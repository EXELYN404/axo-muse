//! Axo Pass: subscription status and verifier-backed activation.
//!
//! The client holds no signing secret. Activation forwards the order and this
//! device's id to the claim verifier, which checks Trakteer, refuses an order
//! that is already bound to another device, and returns a claim signed with its
//! Ed25519 key. This process only verifies that signature against the pinned
//! public key before it stores anything.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use axo_billing::{Claim, ClaimError};

use super::ApiError;
use crate::AppState;

pub async fn status(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let status = state.billing.status()?;
    Ok(Json(serde_json::to_value(status).unwrap_or_default()))
}

#[derive(Debug, Deserialize, Default)]
pub struct VerifyBody {
    #[serde(default, alias = "query")]
    pub order_id_or_email: String,
}

#[derive(Debug, Serialize)]
struct ClaimRequest<'a> {
    order_id_or_email: &'a str,
    device_id: &'a str,
}

/// A release build pins the deployed Worker with `AXO_VERIFIER_URL`; a runtime
/// variable still wins, so a self-hosted verifier needs no rebuild.
pub(crate) fn verifier_url() -> Result<String, ApiError> {
    let configured = std::env::var("AXO_VERIFIER_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| option_env!("AXO_VERIFIER_URL").map(str::to_string));
    match configured {
        Some(value) => Ok(value.trim().trim_end_matches('/').to_string()),
        None => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "activation needs the claim verifier; set AXO_VERIFIER_URL",
        )),
    }
}

pub async fn verify(
    State(state): State<AppState>,
    Json(body): Json<VerifyBody>,
) -> Result<Json<Value>, ApiError> {
    let query = body.order_id_or_email.trim().to_string();
    if query.is_empty() {
        return Err(ApiError::bad_request(
            "enter the Trakteer order id or the email you paid with",
        ));
    }
    if !state.billing.verifier_ready() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "this build has no claim verifier key; set AXO_CLAIM_PUBLIC_KEY",
        ));
    }
    let base = verifier_url()?;
    let device = state.billing.device_id();

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|error| ApiError::internal(format!("{error:#}")))?;
    let response = client
        .post(format!("{base}/claim"))
        .json(&ClaimRequest {
            order_id_or_email: &query,
            device_id: &device,
        })
        .send()
        .await
        .map_err(|error| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("cannot reach the claim verifier: {error}"),
            )
        })?;

    let code = response.status();
    let payload: Value = response.json().await.unwrap_or(Value::Null);
    if !code.is_success() {
        let message = payload
            .get("error")
            .and_then(|value| value.as_str())
            .unwrap_or("the claim verifier refused this order")
            .to_string();
        return Err(match code.as_u16() {
            409 => ApiError::new(StatusCode::CONFLICT, message),
            402 => ApiError::new(StatusCode::PAYMENT_REQUIRED, message),
            400 | 404 | 422 => ApiError::bad_request(message),
            _ => ApiError::new(StatusCode::BAD_GATEWAY, message),
        });
    }

    let claim: Claim = serde_json::from_value(
        payload.get("claim").cloned().unwrap_or(payload),
    )
    .map_err(|error| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!("the verifier answered an unreadable claim: {error}"),
        )
    })?;

    match state.billing.apply_claim(&claim) {
        Ok(outcome) => Ok(Json(json!({
            "ok": true,
            "renewed": outcome.renewed,
            "status": outcome.status,
        }))),
        Err(ClaimError::AlreadyClaimedByAnotherDevice) => Err(ApiError::new(
            StatusCode::CONFLICT,
            ClaimError::AlreadyClaimedByAnotherDevice.to_string(),
        )),
        Err(error @ ClaimError::AmountTooLow { .. }) => {
            Err(ApiError::new(StatusCode::PAYMENT_REQUIRED, error.to_string()))
        }
        Err(error @ ClaimError::InvalidClaim(_)) => Err(ApiError::bad_request(error.to_string())),
        Err(ClaimError::VerifierNotConfigured) => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            ClaimError::VerifierNotConfigured.to_string(),
        )),
        Err(ClaimError::Storage(message)) => Err(ApiError::internal(message)),
    }
}
