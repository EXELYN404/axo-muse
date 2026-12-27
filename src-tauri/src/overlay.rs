//! Native bridge for the floating Axo companion overlay.
//!
//! The web app publishes its live presence (`axo_presence`, `axo_progress`,
//! `axo_state`). On Windows and other desktop builds this keeps an
//! always-on-top, undecorated window that loads `overlay.html`. On Android the
//! same payloads go to the foreground overlay service through the
//! `tauri-plugin-axo-overlay` bridge.

use std::sync::Mutex;

use tauri::{AppHandle, Manager, Runtime, State};
use tauri_plugin_axo_overlay::PresencePayload;

#[derive(Default)]
pub struct OverlayState(Mutex<PresencePayload>);

fn lock(state: &OverlayState) -> Result<PresencePayload, String> {
    state
        .0
        .lock()
        .map(|guard| guard.clone())
        .map_err(|_| "overlay state is unavailable".to_string())
}

fn broadcast<R: Runtime>(app: &AppHandle<R>, payload: &PresencePayload) {
    #[cfg(target_os = "android")]
    {
        let _ = tauri_plugin_axo_overlay::push(app, "axoPresence", payload);
    }
    #[cfg(desktop)]
    {
        desktop::update(app, payload);
    }
    #[cfg(not(any(desktop, target_os = "android")))]
    let _ = (app, payload);
}

#[tauri::command]
pub fn axo_presence<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, OverlayState>,
    presence: PresencePayload,
) -> Result<(), String> {
    {
        let mut guard = state
            .0
            .lock()
            .map_err(|_| "overlay state is unavailable".to_string())?;
        *guard = presence.clone();
    }
    broadcast(&app, &presence);
    Ok(())
}

#[tauri::command]
pub fn axo_progress<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, OverlayState>,
    label: String,
) -> Result<(), String> {
    let payload = {
        let mut guard = state
            .0
            .lock()
            .map_err(|_| "overlay state is unavailable".to_string())?;
        guard.label = label;
        guard.clone()
    };
    broadcast(&app, &payload);
    Ok(())
}

#[tauri::command]
pub fn axo_state<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, OverlayState>,
    value: String,
) -> Result<(), String> {
    let payload = {
        let mut guard = state
            .0
            .lock()
            .map_err(|_| "overlay state is unavailable".to_string())?;
        guard.state = value;
        guard.clone()
    };
    broadcast(&app, &payload);
    Ok(())
}

/// The overlay page asks for the current presence when it loads, so a state
/// pushed before the page finished loading is never lost.
#[tauri::command]
pub fn axo_get_presence(state: State<'_, OverlayState>) -> Result<PresencePayload, String> {
    lock(&state)
}

/// A tap on the overlay brings the main Axo window forward and asks it to
/// show the chat.
#[tauri::command]
pub fn axo_open_chat<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        #[cfg(desktop)]
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.eval("window.dispatchEvent(new CustomEvent('axo-open-chat'))");
    }
    Ok(())
}

/// Starts the native window drag from the overlay page. Android uses its
/// `AxoOverlay.dragBy` bridge instead.
#[tauri::command]
pub fn axo_overlay_drag<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    #[cfg(desktop)]
    {
        if let Some(window) = app.get_webview_window("overlay") {
            window.start_dragging().map_err(|error| error.to_string())?;
        }
    }
    #[cfg(not(desktop))]
    let _ = app;
    Ok(())
}

#[cfg(desktop)]
mod desktop {
    use super::*;
    use tauri::{WebviewUrl, WebviewWindow, WebviewWindowBuilder};

    pub fn update<R: Runtime>(app: &AppHandle<R>, payload: &PresencePayload) {
        if !payload.enabled {
            if let Some(window) = app.get_webview_window("overlay") {
                let _ = window.hide();
            }
            return;
        }
        let window = match app.get_webview_window("overlay") {
            Some(window) => window,
            None => match create(app) {
                Some(window) => window,
                None => return,
            },
        };
        let _ = window.show();
        let json = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
        let _ = window.eval(format!(
            "window.__axoOverlayUpdate && window.__axoOverlayUpdate({json})"
        ));
    }

    fn create<R: Runtime>(app: &AppHandle<R>) -> Option<WebviewWindow<R>> {
        let mut builder =
            WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("overlay.html".into()))
                .title("Axo")
                .inner_size(300.0, 132.0)
                .resizable(false)
                .decorations(false)
                .transparent(true)
                .shadow(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .focused(false)
                .visible(true);
        if let Ok(Some(monitor)) = app.primary_monitor() {
            let scale = monitor.scale_factor();
            let size = monitor.size();
            let x = size.width as f64 / scale - 316.0;
            let y = size.height as f64 / scale - 220.0;
            builder = builder.position(x, y);
        }
        builder.build().ok()
    }
}
