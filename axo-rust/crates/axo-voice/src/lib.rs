//! Voice bridge: status of the Pipecat pipeline, neural TTS and fallback helpers.

use std::time::Duration;

pub mod tts;
pub use tts::synthesize;

pub const VERSION: &str = "0.1.0";
pub const DEFAULT_PIPECAT_URL: &str = "http://127.0.0.1:12002";

/// Returns true when the Pipecat server responds on /health.
pub async fn pipecat_reachable(base_url: &str) -> bool {
    let url = format!("{}/health", base_url.trim_end_matches('/'));
    match reqwest::Client::new()
        .get(&url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
    {
        Ok(response) => response.status().is_success(),
        Err(_) => false,
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct VoiceStatus {
    pub pipecat_url: String,
    pub pipecat_online: bool,
    pub mode: String,
    pub fallback: String,
}

pub async fn status(pipecat_url: Option<&str>) -> VoiceStatus {
    let url = pipecat_url
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_PIPECAT_URL)
        .to_string();
    let online = pipecat_reachable(&url).await;
    let mode = if online { "pipecat" } else { "native" }.to_string();
    let fallback = if online {
        "none".to_string()
    } else {
        "webaudio".to_string()
    };
    VoiceStatus {
        pipecat_url: url,
        pipecat_online: online,
        mode,
        fallback,
    }
}
