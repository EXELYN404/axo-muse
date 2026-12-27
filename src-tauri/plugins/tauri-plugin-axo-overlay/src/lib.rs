use serde::{Deserialize, Serialize};
use tauri::{plugin::TauriPlugin, Runtime};

/// The live presence shared by the web app and the native floating overlay.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PresencePayload {
    pub state: String,
    pub label: String,
    pub mode: String,
    pub attention: bool,
    pub enabled: bool,
    pub theme: String,
}

impl Default for PresencePayload {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            label: String::new(),
            mode: "chat".into(),
            attention: false,
            enabled: true,
            theme: "light".into(),
        }
    }
}

#[cfg(target_os = "android")]
pub struct MobileOverlay<R: Runtime>(tauri::plugin::PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::new("axo-overlay")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle =
                    _api.register_android_plugin("co.exelyn.axo.overlay", "AxoOverlayPlugin")?;
                _app.manage(MobileOverlay(handle));
            }
            Ok(())
        })
        .build()
}

/// Forward a presence update to the Android overlay service. On platforms
/// without the Android bridge this is a no-op handled by the caller.
#[cfg(target_os = "android")]
pub fn push<R: Runtime>(
    app: &tauri::AppHandle<R>,
    command: &str,
    payload: &PresencePayload,
) -> Result<(), String> {
    use tauri::Manager;
    let overlay = app
        .try_state::<MobileOverlay<R>>()
        .ok_or_else(|| "overlay bridge is not ready".to_string())?;
    overlay
        .0
        .run_mobile_plugin::<serde_json::Value>(command, payload)
        .map_err(|error| error.to_string())?;
    Ok(())
}
