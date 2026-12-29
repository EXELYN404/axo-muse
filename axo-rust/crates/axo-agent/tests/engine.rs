use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

use axo_agent::db::Db;
use axo_agent::{ChatEvent, ChatRequest, Engine};
use axo_workspace::Workspace;

fn temp_workspace(label: &str) -> Workspace {
    let root = std::env::temp_dir().join(format!("axo-engine-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    Workspace::at(root)
}

/// A throwaway HTTP server that answers one request with a server-sent event
/// stream, so the streaming path is exercised without calling a real provider.
fn spawn_sse_stream(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming().take(4) {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0u8; 8192];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{body}"
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    format!("http://{address}/v1/chat/completions")
}

fn engine_with_endpoint(url: &str) -> Engine {
    let db = Arc::new(Db::open_in_memory().unwrap());
    db.set_provider_endpoint("pollinations", url).unwrap();
    Engine::new(db)
}

fn collect(engine: &Engine, request: ChatRequest, workspace: &Workspace) -> Vec<ChatEvent> {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut events = Vec::new();
        let mut sink = |event: ChatEvent| events.push(event);
        engine.chat(request, Some("- pdf: read PDFs".into()), workspace, &mut sink).await;
        events
    })
}

#[tokio::test]
async fn status_reports_the_free_pool_and_the_full_budget() {
    let engine = engine_with_endpoint("http://127.0.0.1:9/unused");
    let status = engine.status().unwrap();
    assert!(status.models >= 539);
    assert!(status.potential_token_budget >= 7_000_000_000);
    assert_eq!(status.providers.len(), 9);
    assert_eq!(status.routing.len(), 4);
    let pollinations = status.providers.iter().find(|p| p.id == "pollinations").unwrap();
    assert!(pollinations.keyless);
    assert_eq!(pollinations.status, "ready");
}

#[test]
fn streams_deltas_once_and_stages_a_write_for_approval() {
    let url = spawn_sse_stream(concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Here is the page.\\n\\n\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"```axo-file path=demo/index.html\\n<h1>Hello</h1>\\n```\"}}]}\n\n",
        "data: [DONE]\n\n"
    ));
    let engine = engine_with_endpoint(&url);
    let workspace = temp_workspace("stream");

    let events = collect(
        &engine,
        ChatRequest {
            session_id: "test".into(),
            mode: "coding".into(),
            execution: "normal".into(),
            strategy: "balanced".into(),
            council: false,
            preferred_model: String::new(),
            messages: vec![axo_agent::client::ChatMessage {
                role: "user".into(),
                content: "build a page".into(),
            }],
        },
        &workspace,
    );

    let text: String = events
        .iter()
        .filter_map(|event| match event {
            ChatEvent::Delta { text } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Here is the page.\n\n```axo-file path=demo/index.html\n<h1>Hello</h1>\n```");
    assert_eq!(text.matches("Here is the page.").count(), 1);

    let approval = events
        .iter()
        .find_map(|event| match event {
            ChatEvent::Approval { approval } => Some(approval.clone()),
            _ => None,
        })
        .expect("an approval event");
    assert_eq!(approval.files.len(), 1);
    assert_eq!(approval.files[0].path, "demo/index.html");
    assert_eq!(approval.files[0].added, 1);
    assert!(!workspace.root().join("demo/index.html").exists());

    assert!(events.iter().any(|event| matches!(event, ChatEvent::Meta { .. })));
    assert!(events.iter().any(|event| matches!(event, ChatEvent::Done { .. })));

    let written = engine.decide(&approval.id, true, &workspace).unwrap();
    assert_eq!(written.as_deref(), Some("demo/index.html"));
    let content = workspace.read_text("demo/index.html").unwrap();
    assert!(content.contains("<h1>Hello</h1>"));

    let _ = std::fs::remove_dir_all(workspace.root());
}

#[test]
fn declining_an_approval_leaves_the_workspace_untouched() {
    let engine = engine_with_endpoint("http://127.0.0.1:9/unused");
    let workspace = temp_workspace("decline");
    let db = engine.db();
    db.stage_write("batch-x", "demo/notes.md", "# Notes").unwrap();
    assert_eq!(engine.decide("batch-x", false, &workspace).unwrap(), None);
    assert!(!workspace.root().join("demo/notes.md").exists());
    assert_eq!(db.batch("batch-x").unwrap()[0].status, "denied");
    let _ = std::fs::remove_dir_all(workspace.root());
}

#[test]
fn a_provider_error_is_reported_instead_of_a_fake_answer() {
    let engine = engine_with_endpoint("http://127.0.0.1:9/v1/chat/completions");
    let workspace = temp_workspace("error");
    let events = collect(
        &engine,
        ChatRequest {
            session_id: "test".into(),
            mode: "chat".into(),
            execution: "normal".into(),
            strategy: "fastest".into(),
            council: false,
            preferred_model: String::new(),
            messages: vec![axo_agent::client::ChatMessage {
                role: "user".into(),
                content: "hello".into(),
            }],
        },
        &workspace,
    );
    assert!(events.iter().any(|event| matches!(event, ChatEvent::Error { .. })));
    assert!(events
        .iter()
        .filter_map(|event| match event {
            ChatEvent::Delta { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<String>()
        .is_empty());
    let _ = std::fs::remove_dir_all(workspace.root());
}

#[test]
fn an_empty_conversation_is_refused() {
    let engine = engine_with_endpoint("http://127.0.0.1:9/unused");
    let workspace = temp_workspace("empty");
    let events = collect(
        &engine,
        ChatRequest {
            session_id: "test".into(),
            mode: "chat".into(),
            execution: "normal".into(),
            strategy: "balanced".into(),
            council: false,
            preferred_model: String::new(),
            messages: vec![],
        },
        &workspace,
    );
    assert!(matches!(events.last(), Some(ChatEvent::Error { .. })));
    let _ = std::fs::remove_dir_all(workspace.root());
}
