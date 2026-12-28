//! Live Canvas: rewrite one section of a rendered page.
//!
//! The panel keeps the whole document in the client and sends only the section
//! it wants changed, so a revision never regenerates the page from scratch and
//! the parts the person already accepted stay byte-identical.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::ApiError;
use crate::AppState;

const MAX_SECTION: usize = 40_000;
const MAX_INSTRUCTION: usize = 2_000;

#[derive(Debug, Deserialize)]
pub struct ReviseBody {
    #[serde(default)]
    pub page_title: String,
    #[serde(default)]
    pub section_id: String,
    pub section_html: String,
    pub instruction: String,
}

const SYSTEM: &str = "You rewrite one section of an HTML page. Return only the replacement \
markup for that section, starting with the same opening tag it had. Keep every class name, id, \
inline style convention, and language of the original page. Change only what the instruction \
asks for. No markdown fences, no commentary, no <html>, <head>, or <body> wrapper.";

/// Models sometimes wrap HTML in fences even when told not to.
pub fn strip_fences(text: &str) -> String {
    let trimmed = text.trim();
    let without = trimmed
        .strip_prefix("```html")
        .or_else(|| trimmed.strip_prefix("```HTML"))
        .or_else(|| trimmed.strip_prefix("```"))
        .unwrap_or(trimmed);
    without
        .trim_end()
        .strip_suffix("```")
        .unwrap_or(without)
        .trim()
        .to_string()
}

pub async fn revise(
    State(state): State<AppState>,
    Json(body): Json<ReviseBody>,
) -> Result<Json<Value>, ApiError> {
    let instruction = body.instruction.trim().to_string();
    if instruction.is_empty() {
        return Err(ApiError::bad_request("say what should change in this section"));
    }
    if instruction.chars().count() > MAX_INSTRUCTION {
        return Err(ApiError::bad_request("keep the revision request under 2000 characters"));
    }
    let section = body.section_html.trim();
    if section.is_empty() {
        return Err(ApiError::bad_request("the section is empty"));
    }
    if section.len() > MAX_SECTION {
        return Err(ApiError::bad_request("this section is too large to revise in place"));
    }

    let page = if body.page_title.trim().is_empty() {
        "an HTML page".to_string()
    } else {
        format!("the page \"{}\"", body.page_title.trim())
    };
    let prompt = format!(
        "Page: {page}\nSection: {id}\n\nCurrent section markup:\n{section}\n\nRequested change: {instruction}",
        id = if body.section_id.trim().is_empty() { "unknown" } else { body.section_id.trim() },
    );

    let raw = state
        .engine
        .complete(SYSTEM, &prompt, 3_000)
        .await
        .map_err(|error| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("no model could revise this section: {error:#}"),
            )
        })?;
    let revised = strip_fences(&raw);
    if revised.trim().is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "the model returned an empty section",
        ));
    }
    Ok(Json(json!({ "ok": true, "section_html": revised })))
}

#[cfg(test)]
mod tests {
    use super::strip_fences;

    #[test]
    fn fences_are_removed() {
        assert_eq!(strip_fences("```html\n<p>hi</p>\n```"), "<p>hi</p>");
        assert_eq!(strip_fences("<p>hi</p>"), "<p>hi</p>");
        assert_eq!(strip_fences("```\n<section>x</section>"), "<section>x</section>");
    }
}
