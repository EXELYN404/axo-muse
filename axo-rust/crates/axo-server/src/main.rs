use std::path::PathBuf;

use axo_server::routes::agent::spawn_ingestion;
use axo_server::{router, AppState};
use axo_workspace::Workspace;

fn data_dir() -> PathBuf {
    if let Ok(value) = std::env::var("AXO_DATA") {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(".cache")
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "axo_server=info,axo_agent=info".into());
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_target(false)
        .init();

    let data = data_dir();
    let workspace = Workspace::resolve();
    let state = AppState::new(data.clone(), workspace)?;
    let deduped = state.skills.dedupe();
    if deduped > 0 {
        tracing::info!(removed = deduped, "collapsed duplicated skill entries");
    }
    let health = state.engine.status()?;
    tracing::info!(
        models = health.models,
        providers = health.providers.len(),
        skills = state.skills.count(),
        data = %data.display(),
        "axo engine ready"
    );

    if state.skills.count() == 0 || std::env::var("AXO_SKILLS_INGEST").is_ok() {
        spawn_ingestion(&state, 5, 20);
    }

    let app = router(state);
    let port: u16 = std::env::var("AXO_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(12000);
    let address = std::net::SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!(%address, "axo-server listening");
    axum::serve(listener, app).await?;
    Ok(())
}
