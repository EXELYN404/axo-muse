//! Optional Pipecat sidecar for the Windows build.
//!
//! `axo-voice-pipecat/server.py` runs a duplex speech pipeline on port 12002.
//! The shell starts it when a Python runtime and the script are present, and
//! stays silent otherwise: the engine reports `mode: native` from
//! `/api/voice/status` and the UI keeps the Rust/WebAudio voice path, which is
//! the only path on Android.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use tauri::{AppHandle, Manager, Runtime};

const PIPECAT_PORT: u16 = 12002;
const SCRIPT_DIR: &str = "axo-voice-pipecat";

#[derive(Default)]
pub struct Pipecat(Mutex<Option<Child>>);

/// Registers the sidecar state and, on Windows, starts the server when it can.
pub fn attach<R: Runtime>(app: &AppHandle<R>) {
    app.manage(Pipecat::default());
    if !cfg!(target_os = "windows") {
        return;
    }
    if std::env::var("AXO_PIPECAT").is_ok_and(|value| value == "0") {
        tracing::info!("pipecat autostart disabled by AXO_PIPECAT=0");
        return;
    }
    match start(app) {
        Ok(()) => tracing::info!(port = PIPECAT_PORT, "pipecat voice server started"),
        Err(reason) => tracing::info!("pipecat autostart skipped: {reason}"),
    }
}

/// Stops the sidecar so it never outlives the window.
pub fn stop<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<Pipecat>();
    let mut guard = match state.0.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(mut child) = guard.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn start<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    let script = script_path(app).ok_or("server.py is not installed")?;
    let python = python_path(app).ok_or("no Python runtime found")?;
    let log = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("app data directory is unavailable: {error}"))?
        .join("pipecat.log");
    if let Some(parent) = log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let stdout = File::create(&log).map_err(|error| format!("cannot open {log:?}: {error}"))?;
    let stderr = stdout
        .try_clone()
        .map_err(|error| format!("cannot share {log:?}: {error}"))?;
    let child = Command::new(&python)
        .arg(&script)
        .env("AXO_VOICE_PORT", PIPECAT_PORT.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(|error| format!("{} did not start: {error}", python.display()))?;
    let state = app.state::<Pipecat>();
    let mut guard = match state.0.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *guard = Some(child);
    Ok(())
}

fn script_path<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    if let Ok(dir) = app.path().resource_dir() {
        let bundled = dir.join(SCRIPT_DIR).join("server.py");
        if bundled.is_file() {
            return Some(bundled);
        }
    }
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(SCRIPT_DIR)
        .join("server.py");
    checkout.is_file().then_some(checkout)
}

fn python_path<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    if let Ok(value) = std::env::var("AXO_PIPECAT_PYTHON") {
        let candidate = PathBuf::from(value);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Ok(dir) = app.path().resource_dir() {
        for venv in [".venv/Scripts/python.exe", ".venv/bin/python"] {
            let candidate = dir.join(SCRIPT_DIR).join(venv);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    ["python", "python3", "py"]
        .into_iter()
        .find(|name| runtime_responds(name))
        .map(PathBuf::from)
}

fn runtime_responds(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}
