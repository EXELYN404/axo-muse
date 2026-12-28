//! Neural speech from the Microsoft Edge Read Aloud service (same voices the
//! Pipecat server uses, e.g. id-ID-GadisNeural). Returns MP3 bytes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

const WSS_URL: &str = "wss://api.msedgeservices.com/tts/cognitiveservices/websocket/v1";
const TRUSTED_CLIENT_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const SEC_MS_GEC_VERSION: &str = "1-159.0.4402.55";
const CHROMIUM_FULL_VERSION: &str = "159.0.0.0";
const WINDOWS_EPOCH_OFFSET: u64 = 11_644_473_600;
const OUTPUT_FORMAT: &str = "audio-24khz-48kbitrate-mono-mp3";
const IDLE: Duration = Duration::from_secs(25);

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Signature Microsoft requires on the WebSocket URL; it only holds for 5 min.
fn sec_ms_gec() -> String {
    let mut ticks = unix_seconds() + WINDOWS_EPOCH_OFFSET;
    ticks -= ticks % 300;
    let digest = Sha256::digest(format!("{}{TRUSTED_CLIENT_TOKEN}", ticks * 10_000_000));
    digest.iter().map(|b| format!("{b:02X}")).collect()
}

fn random_hex() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:016x}{:016x}", nanos, count.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

fn timestamp() -> String {
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let secs = unix_seconds();
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as usize;
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{} {} {day:02} {year} {:02}:{:02}:{:02} GMT+0000 (Coordinated Universal Time)",
        WEEKDAYS[(days.rem_euclid(7)) as usize],
        MONTHS[month - 1],
        secs / 3600 % 24,
        secs / 60 % 60,
        secs % 60,
    )
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn speech_config() -> String {
    let format = serde_json::to_string(OUTPUT_FORMAT).unwrap_or_default();
    format!(
        "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n{{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":{format}}}}}}}}}",
        timestamp()
    )
}

fn ssml_message(request_id: &str, text: &str, voice: &str) -> String {
    let ssml = format!(
        "<speak version=\"1.0\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xmlns:mstts=\"https://www.w3.org/2001/mstts\" xml:lang=\"en-US\"><voice name=\"{}\"><prosody pitch=\"+0Hz\" rate=\"+0%\" volume=\"+0%\">{}</prosody></voice></speak>",
        xml_escape(voice),
        xml_escape(text)
    );
    format!(
        "X-RequestId:{request_id}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}\r\nPath:ssml\r\n\r\n{ssml}",
        timestamp()
    )
}

fn header_path(head: &str) -> &str {
    head.split("\r\n")
        .find_map(|line| match line.split_once(':') {
            Some(("Path", value)) => Some(value.trim()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Speaks `text` with an Edge neural voice and returns the MP3 audio.
pub async fn synthesize(text: &str, voice: &str) -> Result<Vec<u8>> {
    let text = text.trim();
    if text.is_empty() {
        return Err(anyhow!("text is empty"));
    }
    let voice = if voice.trim().is_empty() {
        "id-ID-GadisNeural"
    } else {
        voice.trim()
    };
    let url = format!(
        "{WSS_URL}?Ocp-Apim-Subscription-Key={TRUSTED_CLIENT_TOKEN}&Sec-MS-GEC={}&Sec-MS-GEC-Version={SEC_MS_GEC_VERSION}&ConnectionId={}",
        sec_ms_gec(),
        random_hex()
    );
    let mut request = url.as_str().into_client_request()?;
    let headers = request.headers_mut();
    let user_agent = format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{CHROMIUM_FULL_VERSION} Safari/537.36 Edg/{CHROMIUM_FULL_VERSION}"
    );
    headers.insert("User-Agent", HeaderValue::from_str(&user_agent)?);
    headers.insert(
        "Origin",
        HeaderValue::from_static("chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold"),
    );
    headers.insert("Pragma", HeaderValue::from_static("no-cache"));
    headers.insert("Cache-Control", HeaderValue::from_static("no-cache"));
    headers.insert(
        "Accept-Language",
        HeaderValue::from_static("en-US,en;q=0.9"),
    );
    let cookie = format!("MUID={}", random_hex().to_uppercase());
    headers.insert("Cookie", HeaderValue::from_str(&cookie)?);

    let connecting = tokio::time::timeout(IDLE, tokio_tungstenite::connect_async(request));
    let (mut socket, _) = connecting
        .await
        .map_err(|_| anyhow!("voice service timed out"))?
        .map_err(|err| anyhow!("voice service refused: {err}"))?;

    let mut audio: Vec<u8> = Vec::new();
    for message in [speech_config(), ssml_message(&random_hex(), text, voice)] {
        socket
            .send(Message::Text(message.into()))
            .await
            .map_err(|err| anyhow!("cannot send text: {err}"))?;
    }

    loop {
        let next = tokio::time::timeout(IDLE, socket.next())
            .await
            .map_err(|_| anyhow!("voice service timed out"))?;
        let Some(frame) = next else { break };
        match frame.map_err(|err| anyhow!("voice stream failed: {err}"))? {
            Message::Text(data) => {
                let (head, _) = match data.split_once("\r\n\r\n") {
                    Some(pair) => pair,
                    None => (data.as_str(), ""),
                };
                if header_path(head) == "turn.end" {
                    break;
                }
            }
            Message::Binary(data) => {
                if data.len() < 2 {
                    continue;
                }
                let n = usize::from(u16::from_be_bytes([data[0], data[1]]));
                if data.len() < 2 + n {
                    continue;
                }
                let head = std::str::from_utf8(&data[2..2 + n]).unwrap_or_default();
                if header_path(head) == "audio" && data.len() > 2 + n {
                    audio.extend_from_slice(&data[2 + n..]);
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    if audio.is_empty() {
        return Err(anyhow!("voice service returned no audio"));
    }
    Ok(audio)
}
