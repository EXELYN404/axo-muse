//! The embedded `axo-server`, so the desktop and Android shells ship the whole
//! engine instead of expecting a terminal beside the app.

use std::net::SocketAddr;
use std::path::PathBuf;

use tauri::{AppHandle, Manager};

/// The loopback port shared with `./dev-all.sh` and the web UI (`src/lib/engine.ts`).
pub const ENGINE_PORT: u16 = 12000;

pub fn engine_url() -> String {
    format!("http://127.0.0.1:{ENGINE_PORT}")
}

/// Boots the engine on a background thread and returns immediately: the window
/// opens while the router, SQLite index, and first-run ingestion warm up. The
/// UI retries `/health`, so nothing here blocks startup.
pub fn spawn(app: &AppHandle) -> Result<(), String> {
    let data = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("app data directory is unavailable: {error}"))?
        .join("engine");
    // The Browser tab launches Obscura from the bundle on desktop; Android has
    // no such binary and the engine falls back on its own.
    if let Ok(resources) = app.path().resource_dir() {
        let file = if cfg!(windows) { "obscura.exe" } else { "obscura" };
        let bundled = resources.join("obscura").join(file);
        if bundled.exists() {
            std::env::set_var("AXO_OBSCURA", &bundled);
        }
        // Bundled Python embeddable and Bun for the Projects runner.
        let runner = resources.join("runner");
        if runner.is_dir() {
            std::env::set_var("AXO_RUNNER_RESOURCES", &runner);
        }
    }
    std::thread::Builder::new()
        .name("axo-engine".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    tracing::error!(%error, "engine runtime failed");
                    return;
                }
            };
            if let Err(error) = runtime.block_on(serve(data)) {
                tracing::error!("{error:#}");
            }
        })
        .map(|_| ())
        .map_err(|error| format!("engine thread failed: {error}"))
}

async fn serve(data: PathBuf) -> anyhow::Result<()> {
    let address = SocketAddr::from(([127, 0, 0, 1], ENGINE_PORT));
    axo_server::embedded::serve(data.clone(), data.join("workspace"), address).await
}

#[tauri::command]
pub fn axo_engine_url() -> String {
    engine_url()
}
