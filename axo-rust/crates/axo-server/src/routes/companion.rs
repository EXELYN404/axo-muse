//! Clipboard quick actions: the floating companion's four verbs.
//!
//! The text never leaves the device except as part of the model request, and
//! only "save" writes anything down.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::ApiError;
use crate::AppState;

const MAX_TEXT: usize = 8_000;

#[derive(Debug, Deserialize)]
pub struct QuickBody {
    pub action: String,
    #[serde(default)]
    pub text: String,
}

/// Unknown actions are rejected instead of guessed.
pub fn normalise_action(action: &str) -> Option<&'static str> {
    match action.trim().to_lowercase().as_str() {
        "summarise" | "summarize" | "ringkas" => Some("summarise"),
        "reply" | "balas" => Some("reply"),
        "explain" | "jelaskan" => Some("explain"),
        "save" | "simpan" => Some("save"),
        _ => None,
    }
}

fn prompt_for(action: &str, text: &str) -> (&'static str, String) {
    match action {
        "summarise" => (
            "Summarise the text the person copied in at most three short sentences. Keep names, \
             numbers, and dates exact. Answer in the language of the text. No preamble.",
            text.to_string(),
        ),
        "reply" => (
            "Draft a short, warm reply to the message the person copied. Match its language and \
             register. Return only the reply text, ready to paste.",
            text.to_string(),
        ),
        _ => (
            "Explain the copied text plainly in at most four sentences: what it says, and what it \
             means for the reader. Answer in the language of the text.",
            text.to_string(),
        ),
    }
}

pub async fn quick(
    State(state): State<AppState>,
    Json(body): Json<QuickBody>,
) -> Result<Json<Value>, ApiError> {
    let action = normalise_action(&body.action)
        .ok_or_else(|| ApiError::bad_request("unknown quick action"))?;
    let text = body.text.trim();
    if text.is_empty() {
        return Err(ApiError::bad_request("there is nothing copied to work with"));
    }
    if text.len() > MAX_TEXT {
        return Err(ApiError::bad_request("that selection is too long for a quick action"));
    }

    if action == "save" {
        let saved = state
            .memory
            .remember(text, "fact", "clipboard", None)
            .map_err(|error| ApiError::internal(format!("{error:#}")))?;
        return Ok(Json(json!({
            "action": action,
            "saved": saved.is_some(),
            "result": if saved.is_some() {
                "Saved to memory."
            } else {
                "Already in memory."
            },
        })));
    }

    let (system, prompt) = prompt_for(action, text);
    let result = state
        .engine
        .complete(system, &prompt, 600)
        .await
        .map_err(|error| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("no model answered the quick action: {error:#}"),
            )
        })?;
    Ok(Json(json!({ "action": action, "result": result.trim() })))
}

#[cfg(test)]
mod tests {
    use super::{normalise_action, prompt_for};

    #[test]
    fn actions_accept_indonesian_and_english() {
        assert_eq!(normalise_action("Ringkas"), Some("summarise"));
        assert_eq!(normalise_action(" balas "), Some("reply"));
        assert_eq!(normalise_action("explain"), Some("explain"));
        assert_eq!(normalise_action("delete"), None);
    }

    #[test]
    fn each_action_has_its_own_instruction() {
        let (summarise, _) = prompt_for("summarise", "x");
        let (reply, _) = prompt_for("reply", "x");
        let (explain, _) = prompt_for("explain", "x");
        assert_ne!(summarise, reply);
        assert_ne!(reply, explain);
        assert_ne!(summarise, explain);
    }
}
