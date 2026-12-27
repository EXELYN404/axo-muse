//! One streaming chat endpoint. Every token comes from the routed model.

use std::convert::Infallible;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use tokio::sync::mpsc;

use crate::AppState;

pub async fn chat(
    State(state): State<AppState>,
    Json(request): Json<axo_agent::ChatRequest>,
) -> Response {
    let (sender, mut receiver) = mpsc::unbounded_channel::<axo_agent::ChatEvent>();

    let query = request
        .messages
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .map(|message| message.content.clone())
        .unwrap_or_default();
    let session_id = request.session_id.clone();

    let engine = state.engine.clone();
    let skills = state.skills.clone();
    let workspace = state.workspace.clone();

    tokio::spawn(async move {
        let skill_context = if query.trim().is_empty() {
            None
        } else {
            let registry = skills.clone();
            tokio::task::spawn_blocking(move || registry.context_for(&query, 5))
                .await
                .unwrap_or(None)
        };
        if skill_context.is_some() {
            let _ = sender.send(axo_agent::ChatEvent::Tool {
                id: "skills".to_string(),
                name: "skills".to_string(),
                status: "done".to_string(),
                detail: Some("retrieved matching skills".to_string()),
                ms: None,
            });
        }
        // Let every mode read what the person already has in the workspace.
        let workspace_context = workspace_digest(&workspace);
        if workspace_context.is_some() {
            let _ = sender.send(axo_agent::ChatEvent::Tool {
                id: "workspace-read".to_string(),
                name: "read".to_string(),
                status: "done".to_string(),
                detail: Some("read workspace files".to_string()),
                ms: None,
            });
        }
        let context = match (skill_context, workspace_context) {
            (Some(skills), Some(files)) => Some(format!("{skills}\n\n{files}")),
            (Some(skills), None) => Some(skills),
            (None, Some(files)) => Some(files),
            (None, None) => None,
        };
        let mut emit = |event: axo_agent::ChatEvent| {
            let _ = sender.send(event);
        };
        tracing::info!(session = %session_id, mode = %request.mode, "chat request");
        engine.chat(request, context, &workspace, &mut emit).await;
    });

    let stream = async_stream::stream! {
        while let Some(event) = receiver.recv().await {
            let name = event.name().to_string();
            let payload = event.payload();
            let finished = name == "done";
            yield Ok::<Event, Infallible>(Event::default().event(name).data(payload));
            if finished {
                break;
            }
        }
    };

    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// A compact listing of the workspace: every path plus bounded text of small
/// source, document and data files, so Chat can review the real artifacts.
fn workspace_digest(workspace: &axo_workspace::Workspace) -> Option<String> {
    const MAX_TOTAL: usize = 5_000;
    const MAX_FILE: usize = 1_600;
    let projects = workspace.projects().ok()?;
    let files: Vec<_> = projects.iter().flat_map(|project| project.files.iter()).collect();
    if files.is_empty() {
        return None;
    }
    let mut output = String::from("Files currently in the local workspace:\n");
    let mut budget = MAX_TOTAL;
    for file in files {
        output.push_str(&format!("- {} ({} bytes, {})\n", file.path, file.size, file.kind));
        let extension = file
            .path
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let readable = matches!(
            extension.as_str(),
            "md" | "txt" | "html" | "htm" | "css" | "js" | "mjs" | "jsx" | "ts" | "tsx"
                | "json" | "csv" | "py" | "rs" | "toml" | "yml" | "yaml" | "sql" | "svg"
        );
        if !readable || file.size > 300_000 || budget == 0 {
            continue;
        }
        let Ok(content) = workspace.read_text(&file.path) else { continue };
        let take = content.len().min(MAX_FILE).min(budget);
        let slice: String = content.chars().take(take).collect();
        output.push_str("```\n");
        output.push_str(&slice);
        if slice.len() < content.len() {
            output.push_str("\n… (truncated)");
        }
        output.push_str("\n```\n");
        budget = budget.saturating_sub(slice.len().min(budget));
    }
    Some(output)
}
