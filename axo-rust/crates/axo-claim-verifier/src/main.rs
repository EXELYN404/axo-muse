//! Runs the Axo Pass claim verifier.
//!
//! `axo-claim-verifier init` creates the signing key and prints the public key
//! to pin into the client build. `axo-claim-verifier serve` (the default) reads
//! Trakteer with the creator key from `TRAKTEER_API_KEY` and answers signed
//! claims on `AXO_VERIFIER_ADDR`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use axo_billing::trakteer::{self, Support};
use axo_billing::CLAIM_KEY_ID;
use axo_claim_verifier::{issue, Bindings, IssueError, Issuer};

struct App {
    issuer: Issuer,
    bindings: Mutex<Bindings>,
    fixtures: Option<Vec<Support>>,
}

fn env_or(key: &str, fallback: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn db_path() -> PathBuf {
    PathBuf::from(env_or("AXO_VERIFIER_DB", "verifier.db"))
}

fn key_path() -> PathBuf {
    let configured = std::env::var("AXO_VERIFIER_KEY_FILE").ok();
    configured
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| db_path().with_extension("key"))
}

fn load_issuer() -> Result<Issuer> {
    if let Ok(seed) = std::env::var("AXO_VERIFIER_KEY") {
        if !seed.trim().is_empty() {
            return Issuer::from_seed_hex(&seed);
        }
    }
    let path = key_path();
    let (issuer, created) = Issuer::load_or_create(&path)?;
    if created {
        tracing::warn!(path = %path.display(), "created a new signing key");
    }
    Ok(issuer)
}

fn load_fixtures() -> Result<Option<Vec<Support>>> {
    let Ok(path) = std::env::var("AXO_VERIFIER_FIXTURES") else {
        return Ok(None);
    };
    if path.trim().is_empty() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read the fixture list at {path}"))?;
    let supports: Vec<Support> = serde_json::from_str(&raw).context("fixtures are not a support array")?;
    tracing::warn!(count = supports.len(), "serving fixture supports; Trakteer is not queried");
    Ok(Some(supports))
}

#[derive(Debug, Deserialize, Default)]
struct ClaimBody {
    #[serde(default, alias = "query")]
    order_id_or_email: String,
    #[serde(default)]
    device_id: String,
}

async fn health(State(app): State<std::sync::Arc<App>>) -> Json<serde_json::Value> {
    Json(json!({
        "ok": true,
        "key_id": CLAIM_KEY_ID,
        "public_key": app.issuer.public_hex(),
        "fixtures": app.fixtures.is_some(),
    }))
}

async fn public_key(State(app): State<std::sync::Arc<App>>) -> Json<serde_json::Value> {
    Json(json!({ "key_id": CLAIM_KEY_ID, "public_key": app.issuer.public_hex() }))
}

async fn claim(
    State(app): State<std::sync::Arc<App>>,
    Json(body): Json<ClaimBody>,
) -> Response {
    let query = body.order_id_or_email.trim().to_string();
    let device = body.device_id.trim().to_string();
    if query.is_empty() || device.is_empty() {
        return error(StatusCode::BAD_REQUEST, "send an order id or email and a device id");
    }
    let support = match lookup(&app, &query).await {
        Ok(Some(support)) => support,
        Ok(None) => {
            return error(
                StatusCode::NOT_FOUND,
                "no Trakteer support matches that order id or email",
            )
        }
        Err(failure) => {
            return error(StatusCode::BAD_GATEWAY, &format!("{failure:#}"));
        }
    };

    let result = {
        let bindings = app.bindings.lock().unwrap_or_else(|poison| poison.into_inner());
        issue(&bindings, &app.issuer, &support, &device, &query, axo_billing::now())
    };
    match result {
        Ok(claim) => {
            tracing::info!(order = %claim.order_id, device = %claim.device_id, "signed a claim");
            Json(json!({ "claim": claim })).into_response()
        }
        Err(IssueError::AlreadyBoundToAnotherDevice) => error(
            StatusCode::CONFLICT,
            &IssueError::AlreadyBoundToAnotherDevice.to_string(),
        ),
        Err(failure @ IssueError::DeviceNotBound)
        | Err(failure @ IssueError::InvalidDeviceId)
        | Err(failure @ IssueError::NotSettled { .. }) => {
            error(StatusCode::BAD_REQUEST, &failure.to_string())
        }
        Err(failure @ IssueError::AmountTooLow { .. }) => {
            error(StatusCode::PAYMENT_REQUIRED, &failure.to_string())
        }
        Err(IssueError::Storage(message)) => error(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn lookup(app: &App, query: &str) -> Result<Option<Support>> {
    match &app.fixtures {
        Some(list) => Ok(list.iter().find(|support| support.matches(query)).cloned()),
        None => trakteer::find_support(query).await,
    }
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

async fn serve() -> Result<()> {
    let issuer = load_issuer()?;
    let fixtures = load_fixtures()?;
    let app = std::sync::Arc::new(App {
        issuer,
        bindings: Mutex::new(Bindings::open(&db_path())?),
        fixtures,
    });
    tracing::info!(public_key = %app.issuer.public_hex(), "pin this key into the client build");
    if app.fixtures.is_none() && std::env::var("TRAKTEER_API_KEY").is_err() {
        tracing::warn!("TRAKTEER_API_KEY is not set; live lookups will fail");
    }

    let router = Router::new()
        .route("/health", get(health))
        .route("/public-key", get(public_key))
        .route("/claim", post(claim))
        .with_state(app);

    let address: SocketAddr = env_or("AXO_VERIFIER_ADDR", "127.0.0.1:12010")
        .parse()
        .context("AXO_VERIFIER_ADDR is not a socket address")?;
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!(%address, "claim verifier listening");
    axum::serve(listener, router).await?;
    Ok(())
}

fn init() -> Result<()> {
    let (issuer, created) = Issuer::load_or_create(&key_path())?;
    if !created {
        tracing::warn!("key already existed; the public key below is unchanged");
    }
    println!("key_id      {}", CLAIM_KEY_ID);
    println!("public_key  {}", issuer.public_hex());
    println!("key_file    {}", key_path().display());
    println!();
    println!("Build the client with AXO_CLAIM_PUBLIC_KEY=<public_key>.");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = env_or("RUST_LOG", "axo_claim_verifier=info");
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_target(false)
        .init();
    match std::env::args().nth(1).as_deref() {
        Some("init") => init(),
        Some("serve") | None => serve().await,
        Some(other) => anyhow::bail!("unknown command {other}; use init or serve"),
    }
}
