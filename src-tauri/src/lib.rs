mod engine;
mod overlay;
mod voice;

use tracing_subscriber::EnvFilter;

fn init_logging() {
    let filter =
        std::env::var("RUST_LOG").unwrap_or_else(|_| "axo_server=info,axo_agent=info,axo=info".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(filter))
        .with_target(false)
        .try_init();
}

/// Starts the Axo window. The shell owns the windows, the floating companion
/// overlay, the embedded `axo-server`, and the app lifecycle; the bundled web UI
/// talks to that engine over loopback HTTP and SSE.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_logging();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_axo_overlay::init())
        .manage(overlay::OverlayState::default())
        .setup(|app| {
            voice::attach(app.handle());
            if let Err(error) = engine::spawn(app.handle()) {
                tracing::error!("axo engine did not start: {error}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            overlay::axo_presence,
            overlay::axo_progress,
            overlay::axo_state,
            overlay::axo_get_presence,
            overlay::axo_open_chat,
            overlay::axo_overlay_drag,
            engine::axo_engine_url,
        ])
        .build(tauri::generate_context!())
        .expect("failed to start Axo");
    app.run(|handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            voice::stop(handle);
        }
    });
}
