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
        let context = if query.trim().is_empty() {
            None
        } else {
            let registry = skills.clone();
            tokio::task::spawn_blocking(move || registry.context_for(&query, 5))
                .await
                .unwrap_or(None)
        };
        if context.is_some() {
            let _ = sender.send(axo_agent::ChatEvent::Tool {
                id: "skills".to_string(),
                name: "skills".to_string(),
                status: "done".to_string(),
                detail: Some("retrieved matching skills".to_string()),
                ms: None,
            });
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
