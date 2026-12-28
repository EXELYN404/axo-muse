//! Account sign-in: the gate in front of the app, and the Pro certificate it
//! carries with it.
//!
//! The password never reaches this process in a form we keep: it is forwarded
//! to the verifier over TLS, and only the session token comes back. The claim
//! that arrives with a Pro sign-in is verified against the pinned Ed25519 key
//! before it is stored, so a tampered answer cannot unlock anything.

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use axo_billing::{Account, Claim, ClaimError};

use super::subscription::verifier_url;
use super::ApiError;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct RegisterBody {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginBody {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub replace_oldest_device: bool,
}

#[derive(Debug, Deserialize)]
struct WorkerUser {
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    created_at: i64,
}

#[derive(Debug, Deserialize)]
struct WorkerDevices {
    #[serde(default)]
    active: i64,
    #[serde(default)]
    max: i64,
}

#[derive(Debug, Deserialize)]
struct WorkerAccount {
    #[serde(default)]
    devices: Option<WorkerDevices>,
}

#[derive(Debug, Deserialize)]
struct WorkerReply {
    #[serde(default)]
    session_token: String,
    user: WorkerUser,
    #[serde(default)]
    account: Option<WorkerAccount>,
    #[serde(default)]
    claim: Option<Claim>,
}

fn device_name() -> String {
    let os = std::env::consts::OS;
    let label = match os {
        "android" => "Android",
        "windows" => "Windows",
        "macos" => "macOS",
        "ios" => "iOS",
        "linux" => "Linux",
        other => other,
    };
    format!("Axo on {label}")
}

async fn post_worker(path: &str, body: &Value) -> Result<(StatusCode, Value), ApiError> {
    let base = verifier_url()?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|error| ApiError::internal(format!("{error:#}")))?;
    let response = client
        .post(format!("{base}{path}"))
        .json(body)
        .send()
        .await
        .map_err(|error| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("cannot reach the Axo account service: {error}"),
            )
        })?;
    let status = response.status();
    let payload: Value = response.json().await.unwrap_or(Value::Null);
    Ok((status, payload))
}

fn worker_error(status: StatusCode, payload: &Value) -> Response {
    let message = payload
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("the account service refused this request");
    let code = payload
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("REQUEST_REFUSED");
    let mapped = match status.as_u16() {
        400 | 404 | 422 => StatusCode::BAD_REQUEST,
        401 => StatusCode::UNAUTHORIZED,
        409 => StatusCode::CONFLICT,
        402 => StatusCode::PAYMENT_REQUIRED,
        _ => StatusCode::BAD_GATEWAY,
    };
    (
        mapped,
        Json(json!({
            "error": message,
            "code": code,
            "devices": payload.get("devices").cloned().unwrap_or(Value::Null),
            "max_devices": payload.get("max_devices").cloned().unwrap_or(Value::Null),
        })),
    )
        .into_response()
}

fn complete(state: &AppState, status: StatusCode, payload: Value) -> Result<Response, ApiError> {
    if !status.is_success() {
        return Ok(worker_error(status, &payload));
    }
    let reply: WorkerReply = serde_json::from_value(payload).map_err(|error| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!("the account service answered something unreadable: {error}"),
        )
    })?;
    let devices = reply
        .account
        .as_ref()
        .and_then(|account| account.devices.as_ref());
    let account = Account {
        name: reply.user.name.clone(),
        email: reply.user.email.clone(),
        session_token: reply.session_token,
        devices_active: devices.map(|list| list.active).unwrap_or(1),
        devices_max: devices.map(|list| list.max).unwrap_or(2),
        created_at: reply.user.created_at,
    };
    state.billing.set_account(&account)?;

    // A Pro sign-in ships its certificate; storing it is what makes
    // `/api/subscription/status` answer `pro` right away.
    let mut warning = None;
    if let Some(claim) = reply.claim {
        match state.billing.apply_claim(&claim) {
            Ok(_) => {}
            Err(error @ ClaimError::AlreadyClaimedByAnotherDevice) => {
                warning = Some(error.to_string())
            }
            Err(error) => warning = Some(error.to_string()),
        }
    }
    let subscription = state.billing.status()?;
    Ok(Json(json!({
        "ok": true,
        "authenticated": true,
        "user": { "name": account.name, "email": account.email },
        "devices": { "active": account.devices_active, "max": account.devices_max },
        "subscription": subscription,
        "warning": warning,
    }))
    .into_response())
}

pub async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterBody>,
) -> Result<Response, ApiError> {
    let name = body.name.trim().to_string();
    let email = body.email.trim().to_string();
    let password = body.password;
    if name.chars().count() < 2 {
        return Err(ApiError::bad_request("write your name, at least two characters"));
    }
    if !email.contains('@') || !email.contains('.') {
        return Err(ApiError::bad_request("that email address is not valid"));
    }
    if password.chars().count() < 6 {
        return Err(ApiError::bad_request("use a password of at least six characters"));
    }
    let device = state.billing.device_id();
    let (status, payload) = post_worker(
        "/auth/register",
        &json!({
            "name": name,
            "email": email,
            "password": password,
            "device_id": device,
            "device_name": device_name(),
        }),
    )
    .await?;
    complete(&state, status, payload)
}

pub async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginBody>,
) -> Result<Response, ApiError> {
    let email = body.email.trim().to_string();
    if email.is_empty() || body.password.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "email or password is wrong",
        ));
    }
    let device = state.billing.device_id();
    let (status, payload) = post_worker(
        "/auth/login",
        &json!({
            "email": email,
            "password": body.password,
            "device_id": device,
            "device_name": device_name(),
            "replace_oldest_device": body.replace_oldest_device,
        }),
    )
    .await?;
    complete(&state, status, payload)
}

pub async fn logout(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let device = state.billing.device_id();
    if let Some(account) = state.billing.account()? {
        if !account.session_token.is_empty() {
            // A failed revoke must never trap the person inside a session.
            let _ = post_worker(
                "/auth/logout",
                &json!({ "session_token": account.session_token, "device_id": device }),
            )
            .await;
        }
    }
    state.billing.clear_account()?;
    Ok(Json(json!({ "ok": true, "authenticated": false })))
}

pub async fn me(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let device = state.billing.device_id();
    let account = state.billing.account()?;
    Ok(Json(match account {
        Some(account) => json!({
            "authenticated": true,
            "user": { "name": account.name, "email": account.email },
            "devices": { "active": account.devices_active, "max": account.devices_max },
            "device_id": device,
        }),
        None => json!({
            "authenticated": false,
            "user": Value::Null,
            "devices": Value::Null,
            "device_id": device,
        }),
    }))
}
