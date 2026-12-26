/// Starts the Axo window. The bundled web UI talks to the local `axo-server`
/// over HTTP, so the shell only owns the window and the app lifecycle.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("failed to start Axo");
}
