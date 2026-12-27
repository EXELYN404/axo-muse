mod overlay;

/// Starts the Axo window. The bundled web UI talks to the local `axo-server`
/// over HTTP, so the shell only owns the windows, the floating companion
/// overlay and the app lifecycle.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_axo_overlay::init())
        .manage(overlay::OverlayState::default())
        .invoke_handler(tauri::generate_handler![
            overlay::axo_presence,
            overlay::axo_progress,
            overlay::axo_state,
            overlay::axo_get_presence,
            overlay::axo_open_chat,
            overlay::axo_overlay_drag,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Axo");
}
