//! A small Chrome DevTools Protocol client over a single WebSocket.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

pub struct Cdp {
    outbound: mpsc::UnboundedSender<String>,
    pending: Pending,
    next_id: Arc<AtomicU64>,
    /// Set once `Target.attachToTarget` bound this client to a page.
    session: Option<String>,
}

impl Cdp {
    pub async fn connect(ws_url: &str) -> Result<Self> {
        let (socket, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|error| anyhow::anyhow!("connecting to the browser failed: {error}"))?;
        let (mut sink, mut stream) = socket.split();
        let (outbound, mut queue) = mpsc::unbounded_channel::<String>();
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));

        tokio::spawn(async move {
            while let Some(text) = queue.recv().await {
                if sink.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });

        let callbacks = Arc::clone(&pending);
        tokio::spawn(async move {
            while let Some(message) = stream.next().await {
                let Ok(message) = message else { break };
                let text = match message {
                    Message::Text(text) => text.to_string(),
                    Message::Binary(bytes) => String::from_utf8_lossy(&bytes).to_string(),
                    Message::Close(_) => break,
                    _ => continue,
                };
                let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
                if let Some(id) = value["id"].as_u64() {
                    if let Some(sender) = callbacks.lock().unwrap().remove(&id) {
                        let _ = sender.send(value);
                    }
                }
            }
        });

        Ok(Self {
            outbound,
            pending,
            next_id: Arc::new(AtomicU64::new(1)),
            session: None,
        })
    }

    /// A handle onto one attached page; it shares the socket of its parent.
    pub fn attach(&self, session: &str) -> Self {
        Self {
            outbound: self.outbound.clone(),
            pending: Arc::clone(&self.pending),
            next_id: Arc::clone(&self.next_id),
            session: Some(session.to_string()),
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, sender);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = &self.session {
            message["sessionId"] = json!(session);
        }
        let payload = message.to_string();
        self.outbound
            .send(payload)
            .map_err(|_| anyhow::anyhow!("the browser connection is closed"))?;
        let value = tokio::time::timeout(std::time::Duration::from_secs(30), receiver)
            .await
            .map_err(|_| anyhow::anyhow!("{method} timed out"))?
            .map_err(|_| anyhow::anyhow!("{method} was cancelled"))?;
        if let Some(error) = value.get("error") {
            bail!("{method} failed: {error}");
        }
        Ok(value["result"].clone())
    }

    pub async fn evaluate(&self, expression: &str) -> Result<Value> {
        let result = self
            .call(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": true, "awaitPromise": true }),
            )
            .await?;
        Ok(result["result"]["value"].clone())
    }
}
