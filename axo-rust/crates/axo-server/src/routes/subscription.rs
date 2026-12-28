//! Axo Pass: subscription status and Trakteer activation.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use axo_billing::trakteer;
use axo_billing::ClaimError;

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

/// The key never leaves this process: the response only carries the resulting
/// subscription state.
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

    let supports = trakteer::fetch_supports(50)
        .await
        .map_err(|error| ApiError::new(StatusCode::BAD_GATEWAY, format!("{error:#}")))?;
    let support = supports
        .iter()
        .find(|support| support.matches(&query))
        .cloned()
        .ok_or_else(|| {
            ApiError::not_found("no Trakteer support matches that order id or email")
        })?;

    match state.billing.claim(&support, &query) {
        Ok(outcome) => Ok(Json(json!({
            "ok": true,
            "renewed": outcome.renewed,
            "status": outcome.status,
        }))),
        Err(ClaimError::AlreadyClaimedByAnotherDevice) => Err(ApiError::new(
            StatusCode::CONFLICT,
            ClaimError::AlreadyClaimedByAnotherDevice.to_string(),
        )),
        Err(error @ ClaimError::DeviceNotBound) => {
            Err(ApiError::bad_request(error.to_string()))
        }
        Err(error @ ClaimError::AmountTooLow { .. }) => {
            Err(ApiError::new(StatusCode::PAYMENT_REQUIRED, error.to_string()))
        }
        Err(error @ ClaimError::NotPaid { .. }) => Err(ApiError::bad_request(error.to_string())),
        Err(ClaimError::Storage(message)) => Err(ApiError::internal(message)),
    }
}
