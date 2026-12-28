//! One streaming chat endpoint. Every token comes from the routed model.

use std::convert::Infallible;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use tokio::sync::mpsc;

use crate::research;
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
    let council = request.council;
    let pro = council_allowed(&state);
    let memory = state.memory.clone();
    let search_paths = state.browser.search_paths().to_vec();
    tokio::spawn(async move {
        if council && !pro {
            let _ = sender.send(axo_agent::ChatEvent::Error {
                message: "The Council runs on Axo Pro. Activate a pass in Settings, or set \
                          AXO_COUNCIL_ALWAYS=1 on a self-hosted engine."
                    .to_string(),
            });
            let _ = sender.send(axo_agent::ChatEvent::Done {
                input_tokens: 0,
                output_tokens: 0,
            });
            return;
        }
        let skill_context = if query.trim().is_empty() {
            None
        } else {
            let registry = skills.clone();
            let lookup = query.clone();
            tokio::task::spawn_blocking(move || registry.context_for(&lookup, 5))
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
        // Research mode opens real pages; the model then answers from them.
        let research_context = if request.mode == "research" && !query.trim().is_empty() {
            let _ = sender.send(axo_agent::ChatEvent::Tool {
                id: "browser-research".to_string(),
                name: "browser".to_string(),
                status: "running".to_string(),
                detail: Some("opening live pages".to_string()),
                ms: None,
            });
            let started = std::time::Instant::now();
            let sources = research::gather(&query, &search_paths).await;
            let detail = if sources.is_empty() {
                "no page could be opened".to_string()
            } else {
                sources
                    .iter()
                    .map(|source| source.url.clone())
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            let _ = sender.send(axo_agent::ChatEvent::Tool {
                id: "browser-research".to_string(),
                name: "browser".to_string(),
                status: "done".to_string(),
                detail: Some(detail),
                ms: Some(started.elapsed().as_millis() as u64),
            });
            research::context(&sources)
        } else {
            None
        };
        let memory_context = memory.context_for(&query, 6).unwrap_or(None);
        if memory_context.is_some() {
            let _ = sender.send(axo_agent::ChatEvent::Tool {
                id: "memory".to_string(),
                name: "memory".to_string(),
                status: "done".to_string(),
                detail: Some("recalled what it knows about you".to_string()),
                ms: None,
            });
        }
        let context = [skill_context, workspace_context, memory_context, research_context]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n");
        let context = (!context.trim().is_empty()).then_some(context);
        // Only what the person said is a fact about them; the reply never is.
        if let Err(error) = memory.ingest(&query, "chat", Some(&session_id)) {
            tracing::warn!(%error, "memory ingest failed");
        }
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

/// Council is a Pro feature; a self-hosted engine can opt out of the gate.
fn council_allowed(state: &AppState) -> bool {
    if std::env::var("AXO_COUNCIL_ALWAYS").ok().as_deref() == Some("1") {
        return true;
    }
    state.billing.status().map(|status| status.is_pro()).unwrap_or(false)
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

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct OpenAiMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Deserialize)]
pub struct OpenAiChatRequest {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub messages: Vec<OpenAiMessage>,
    #[serde(default)]
    pub stream: bool,
}

pub async fn chat_completions(
    State(state): State<AppState>,
    Json(request): Json<OpenAiChatRequest>,
) -> Response {
    let (sender, mut receiver) = mpsc::unbounded_channel::<axo_agent::ChatEvent>();

    let query = request
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.clone())
        .unwrap_or_default();

    let messages: Vec<axo_agent::client::ChatMessage> = request
        .messages
        .into_iter()
        .map(|m| axo_agent::client::ChatMessage { role: m.role, content: m.content })
        .collect();

    let chat_request = axo_agent::ChatRequest {
        session_id: String::new(),
        mode: "chat".to_string(),
        execution: "normal".to_string(),
        strategy: "balanced".to_string(),
        messages,
        council: false,
    };

    let engine = state.engine.clone();
    let skills = state.skills.clone();
    let workspace = state.workspace.clone();

    tokio::spawn(async move {
        let skill_context = if query.trim().is_empty() {
            None
        } else {
            let registry = skills.clone();
            let lookup = query.clone();
            tokio::task::spawn_blocking(move || registry.context_for(&lookup, 5))
                .await
                .unwrap_or(None)
        };
        let workspace_context = workspace_digest(&workspace);
        let context = match (skill_context, workspace_context) {
            (Some(skills), Some(files)) => Some(format!("{skills}\n\n{files}")),
            (Some(skills), None) => Some(skills),
            (None, Some(files)) => Some(files),
            (None, None) => None,
        };
        let mut emit = |event: axo_agent::ChatEvent| {
            let _ = sender.send(event);
        };
        engine.chat(chat_request, context, &workspace, &mut emit).await;
    });

    let model_name = if request.model.is_empty() {
        "axo".to_string()
    } else {
        request.model.clone()
    };

    let stream = async_stream::stream! {
        let mut done = false;
        while let Some(event) = receiver.recv().await {
            match event {
                axo_agent::ChatEvent::Delta { text } => {
                    let chunk = serde_json::json!({
                        "id": "chatcmpl-axo",
                        "object": "chat.completion.chunk",
                        "created": 0,
                        "model": model_name,
                        "choices": [{
                            "index": 0,
                            "delta": { "content": text },
                            "finish_reason": null
                        }]
                    });
                    yield Ok::<Event, Infallible>(Event::default().data(chunk.to_string()));
                }
                axo_agent::ChatEvent::Done { .. } => {
                    let chunk = serde_json::json!({
                        "id": "chatcmpl-axo",
                        "object": "chat.completion.chunk",
                        "created": 0,
                        "model": model_name,
                        "choices": [{
                            "index": 0,
                            "delta": {},
                            "finish_reason": "stop"
                        }]
                    });
                    yield Ok::<Event, Infallible>(Event::default().data(chunk.to_string()));
                    yield Ok::<Event, Infallible>(Event::default().data("[DONE]"));
                    done = true;
                    break;
                }
                axo_agent::ChatEvent::Error { message } => {
                    let chunk = serde_json::json!({ "error": { "message": message } });
                    yield Ok::<Event, Infallible>(Event::default().data(chunk.to_string()));
                    yield Ok::<Event, Infallible>(Event::default().data("[DONE]"));
                    done = true;
                    break;
                }
                _ => {}
            }
            if done { break; }
        }
    };

    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}
