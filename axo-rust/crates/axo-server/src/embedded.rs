//! In-process entry point for the native shells.
//!
//! The Tauri desktop and Android builds link this crate and start the engine on
//! a loopback port, so a packaged app needs no external process. `axo-server`
//! keeps the same wiring here as its binary so both paths behave identically.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use axo_workspace::Workspace;

use crate::routes::agent::spawn_ingestion;
use crate::{router, AppState};

/// Builds the engine state, collapses duplicated skills, and starts the first
/// run skill ingestion when the registry is empty. Must run inside a Tokio
/// runtime because ingestion is a background task.
pub fn boot(data_dir: impl Into<PathBuf>, workspace: impl Into<PathBuf>) -> anyhow::Result<AppState> {
    let state = AppState::new(data_dir.into(), Workspace::at(workspace))?;
    let deduped = state.skills.dedupe();
    if deduped > 0 {
        tracing::info!(removed = deduped, "collapsed duplicated skill entries");
    }
    if state.skills.count() == 0 {
        spawn_ingestion(&state, 5, 20);
    }
    Ok(state)
}

/// Serves the engine on `address`. A port already owned by another Axo engine
/// ends the call successfully, so `tauri dev` can coexist with `./dev-all.sh`.
pub async fn serve(
    data_dir: impl Into<PathBuf>,
    workspace: impl Into<PathBuf>,
    address: SocketAddr,
) -> anyhow::Result<()> {
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            tracing::info!(%address, "another engine owns this port; keeping that instance");
            return Ok(());
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot bind {address}"));
        }
    };
    let state = boot(data_dir, workspace)?;
    tracing::info!(%address, "axo engine listening");
    axum::serve(listener, router(state)).await?;
    Ok(())
}
