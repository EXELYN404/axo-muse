//! The Axo engine: FreeLLMAPI-style model routing, approvals, and streaming.

pub mod artifact;
pub mod office;
pub mod client;
pub mod council;
pub mod crypto;
pub mod db;
pub mod prompts;
pub mod routing;

use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::client::{ChatMessage, CompletionRequest};
use crate::db::{Db, KeyRow, ModelRow};
use crate::routing::Strategy;
use axo_workspace::Workspace;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Deserialize)]
pub struct ChatRequest {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub execution: String,
    #[serde(default)]
    pub strategy: String,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    /// Run the three-specialist council instead of a single model.
    #[serde(default)]
    pub council: bool,
    /// Optional model id override; empty means router decides.
    #[serde(default)]
    pub preferred_model: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderStatus {
    pub id: String,
    pub label: String,
    pub keyless: bool,
    pub keys: i64,
    pub status: String,
    pub models: i64,
    pub monthly_token_budget: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Usage {
    pub tokens_used: i64,
    pub monthly_token_budget: i64,
    pub requests: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineStatus {
    pub mode: String,
    pub strategy: String,
    pub providers: Vec<ProviderStatus>,
    pub models: i64,
    pub usage: Usage,
    pub potential_token_budget: i64,
    pub routing: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApprovalFile {
    pub path: String,
    pub added: i64,
    pub removed: i64,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApprovalPayload {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub files: Vec<ApprovalFile>,
    /// Always `pending` when emitted: the client renders its decision buttons
    /// from this field, so leaving it out hides the approval action entirely.
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArtifactPayload {
    pub path: String,
    pub title: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    #[serde(rename = "clientRender", skip_serializing_if = "Option::is_none")]
    pub client_render: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatEvent {
    Meta { provider: String, model: String, strategy: String },
    Delta { text: String },
    Tool {
        id: String,
        name: String,
        status: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ms: Option<u64>,
    },
    Approval { approval: ApprovalPayload },
    Artifact { artifact: ArtifactPayload },
    Council { experts: Vec<council::ExpertView> },
    Error { message: String },
    Done { input_tokens: i64, output_tokens: i64 },
}

impl ChatEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Meta { .. } => "meta",
            Self::Delta { .. } => "delta",
            Self::Tool { .. } => "tool",
            Self::Approval { .. } => "approval",
            Self::Artifact { .. } => "artifact",
            Self::Council { .. } => "council",
            Self::Error { .. } => "error",
            Self::Done { .. } => "done",
        }
    }

    pub fn payload(&self) -> String {
        match self {
            Self::Meta { provider, model, strategy } => serde_json::json!({
                "provider": provider, "model": model, "strategy": strategy
            }),
            Self::Delta { text } => serde_json::json!({ "text": text }),
            Self::Tool { id, name, status, detail, ms } => serde_json::json!({
                "id": id, "name": name, "status": status, "detail": detail, "ms": ms
            }),
            Self::Approval { approval } => serde_json::to_value(approval).unwrap_or_default(),
            Self::Artifact { artifact } => serde_json::to_value(artifact).unwrap_or_default(),
            Self::Council { experts } => serde_json::json!({ "experts": experts }),
            Self::Error { message } => serde_json::json!({ "message": message }),
            Self::Done { input_tokens, output_tokens } => serde_json::json!({
                "usage": { "input_tokens": input_tokens, "output_tokens": output_tokens }
            }),
        }
        .to_string()
    }
}

pub struct Engine {
    db: Arc<Db>,
    http: reqwest::Client,
    started: Instant,
}

impl Engine {
    pub fn new(db: Arc<Db>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(180))
            .connect_timeout(std::time::Duration::from_secs(20))
            .user_agent(format!("Axo/{VERSION} (+https://github.com/EXELYN404/axo-muse)"))
            .build()
            .unwrap_or_default();
        Self {
            db,
            http,
            started: Instant::now(),
        }
    }

    pub fn db(&self) -> &Arc<Db> {
        &self.db
    }

    pub fn uptime_ms(&self) -> u128 {
        self.started.elapsed().as_millis()
    }

    pub fn status(&self) -> Result<EngineStatus> {
        let (strategy, mode) = self.db.config()?;
        let cooling = self.db.cooling_platforms()?;
        let providers = self.db.providers()?;
        let (tokens_used, requests) = self.db.usage()?;
        let budget: i64 = providers.iter().filter(|p| p.keys > 0).map(|p| p.monthly_token_budget).sum();
        let potential: i64 = providers.iter().map(|p| p.monthly_token_budget).sum();
        let statuses = providers
            .into_iter()
            .map(|provider| {
                let status = if cooling.contains(&provider.id) {
                    "cooling"
                } else if provider.keyless || provider.keys > 0 {
                    "ready"
                } else {
                    "missing-key"
                };
                ProviderStatus {
                    id: provider.id,
                    label: provider.label,
                    keyless: provider.keyless,
                    keys: provider.keys,
                    status: status.to_string(),
                    models: provider.models,
                    monthly_token_budget: provider.monthly_token_budget,
                }
            })
            .collect();
        Ok(EngineStatus {
            mode,
            strategy,
            providers: statuses,
            models: self.db.count_models(),
            usage: Usage { tokens_used, monthly_token_budget: budget, requests },
            potential_token_budget: potential,
            routing: Strategy::all().iter().map(|value| value.to_string()).collect(),
        })
    }

    pub fn models(&self, limit: i64) -> Result<Vec<ModelRow>> {
        self.db.models(limit.clamp(1, 2000))
    }

    pub fn keys(&self) -> Result<Vec<KeyRow>> {
        self.db.keys()
    }

    pub fn add_key(
        &self,
        platform: &str,
        key: &str,
        label: &str,
        base_url: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<KeyRow> {
        self.db.add_key(platform, key, label, base_url, model_id)
    }

    pub fn remove_key(&self, id: i64) -> Result<bool> {
        self.db.remove_key(id)
    }

    pub fn set_config(&self, mode: &str, strategy: &str) -> Result<()> {
        let mode = match mode {
            "full" => "full",
            _ => "zero-setup",
        };
        self.db.set_config(Strategy::parse(strategy).as_str(), mode)
    }

    pub fn execution(&self) -> String {
        self.db
            .setting("execution")
            .ok()
            .flatten()
            .unwrap_or_else(|| "normal".to_string())
    }

    pub fn set_execution(&self, execution: &str) -> Result<String> {
        let value = match execution {
            "manual" | "auto" => execution,
            _ => "normal",
        };
        self.db.set_setting("execution", value)?;
        Ok(value.to_string())
    }

    /// Writes an approved batch. Declining leaves the workspace untouched.
    pub fn decide(&self, batch: &str, approve: bool, workspace: &Workspace) -> Result<Option<String>> {
        let files = self.db.batch(batch)?;
        if files.is_empty() {
            anyhow::bail!("approval `{batch}` does not exist");
        }
        if !approve {
            self.db.resolve_batch(batch, "denied")?;
            return Ok(None);
        }
        let mut first = None;
        for file in files {
            if let Some(bytes) = crate::office::generate(&file.path, &file.content) {
                workspace.write_bytes(&file.path, &bytes)?;
            } else {
                workspace.write(&file.path, &file.content)?;
            }
            if first.is_none() {
                first = Some(file.path);
            }
        }
        self.db.resolve_batch(batch, "approved")?;
        Ok(first)
    }
}

impl Engine {
    pub async fn chat(
        &self,
        request: ChatRequest,
        skill_context: Option<String>,
        workspace: &Workspace,
        emit: &mut (dyn FnMut(ChatEvent) + Send),
    ) {
        let configured_strategy = self
            .db
            .config()
            .map(|(strategy, _)| strategy)
            .unwrap_or_else(|_| "balanced".to_string());
        let strategy = if request.strategy.trim().is_empty() {
            Strategy::parse(&configured_strategy)
        } else {
            Strategy::parse(&request.strategy)
        };
        let mode = if request.mode.trim().is_empty() {
            "chat".to_string()
        } else {
            request.mode.clone()
        };

        let request_text = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "user")
            .map(|message| message.content.clone())
            .unwrap_or_default();

        let system = prompts::with_context(&mode, skill_context.as_deref());
        let mut messages = vec![ChatMessage {
            role: "system".to_string(),
            content: system,
        }];
        for message in &request.messages {
            if message.role == "system" || message.content.trim().is_empty() {
                continue;
            }
            messages.push(message.clone());
        }
        if messages.len() == 1 {
            emit(ChatEvent::Error {
                message: "Send a message before asking Axo to reply.".to_string(),
            });
            return;
        }

        let routes = match self.db.routing_rows() {
            Ok(routes) => routing::order(routes, strategy, &mode),
            Err(error) => {
                emit(ChatEvent::Error {
                    message: format!("The model catalog is unavailable: {error}"),
                });
                return;
            }
        };
        if routes.is_empty() {
            emit(ChatEvent::Tool {
                id: "route".to_string(),
                name: "route".to_string(),
                status: "failed".to_string(),
                detail: Some(
                    "No model has a usable key. Stay on Zero-Setup or add a provider key in Settings."
                        .to_string(),
                ),
                ms: None,
            });
            emit(ChatEvent::Error {
                message: "No model is available. Add a provider key in Settings, or use Zero-Setup."
                    .to_string(),
            });
            emit(ChatEvent::Done {
                input_tokens: 0,
                output_tokens: 0,
            });
            return;
        }

        let execution = if request.execution.trim().is_empty() {
            self.execution()
        } else {
            request.execution.clone()
        };
        // Keep a free-pool fallback in the attempt list so a failing BYOK key
        // never leaves the user without an answer.
        let routes: Vec<_> = if request.preferred_model.trim().is_empty() {
            routes
        } else {
            let filtered: Vec<_> = routes
                .clone()
                .into_iter()
                .filter(|route| route.model_id == request.preferred_model)
                .collect();
            if filtered.is_empty() {
                routes
            } else {
                filtered
            }
        };
        let mut attempts: Vec<_> = routes.iter().take(3).cloned().collect();
        if !attempts.iter().any(|route| route.keyless) {
            if let Some(free) = routes.iter().find(|route| route.keyless) {
                attempts.push(free.clone());
            }
        }
        let attempts: Vec<_> = attempts.into_iter().take(4).collect();
        if request.council {
            council::run(self, &messages, &attempts, emit).await;
            return;
        }
        let mut last_error = String::new();

        for (index, route) in attempts.iter().enumerate() {
            let tool_id = format!("model-{index}");
            let tool_name = format!("{} · {}", route.platform, route.display_name);
            emit(ChatEvent::Tool {
                id: tool_id.clone(),
                name: tool_name.clone(),
                status: "running".to_string(),
                detail: None,
                ms: None,
            });
            emit(ChatEvent::Meta {
                provider: route.platform.clone(),
                model: route.model_id.clone(),
                strategy: strategy.as_str().to_string(),
            });

            let started = Instant::now();
            let mut produced = String::new();
            let result = {
                let mut on_delta = |text: &str| {
                    produced.push_str(text);
                    emit(ChatEvent::Delta {
                        text: text.to_string(),
                    });
                };
                client::stream_completion(
                    &self.http,
                    CompletionRequest {
                        base_url: &route.base_url,
                        api_key: route.key_secret.as_deref(),
                        model: &route.model_id,
                        messages: &messages,
                        temperature: 0.6,
                        max_tokens: Some(if mode == "coding" { 8192 } else { 4096 }),
                    },
                    &mut on_delta,
                )
                .await
            };
            let elapsed = started.elapsed().as_millis() as i64;

            match result {
                Ok(stats) => {
                    let _ = self.db.record_request(
                        &route.platform,
                        &route.model_id,
                        route.key_id,
                        "ok",
                        stats.input_tokens,
                        stats.output_tokens,
                        elapsed,
                        None,
                    );
                    emit(ChatEvent::Tool {
                        id: tool_id,
                        name: tool_name,
                        status: "done".to_string(),
                        detail: Some(format!(
                            "{} in · {} out",
                            stats.input_tokens, stats.output_tokens
                        )),
                        ms: Some(elapsed.max(0) as u64),
                    });
                    let writes =
                        artifact::ensure_requested(&produced, &request_text).unwrap_or(produced);
                    self.publish_writes(&writes, &execution, workspace, emit);
                    emit(ChatEvent::Done {
                        input_tokens: stats.input_tokens,
                        output_tokens: stats.output_tokens,
                    });
                    return;
                }
                Err(error) => {
                    last_error = format!("{error:#}");
                    let _ = self.db.record_request(
                        &route.platform,
                        &route.model_id,
                        route.key_id,
                        "error",
                        0,
                        0,
                        elapsed,
                        Some(&last_error),
                    );
                    self.db
                        .cool_down(&route.platform, &route.model_id, route.key_id, 120);
                    emit(ChatEvent::Tool {
                        id: tool_id,
                        name: tool_name,
                        status: "failed".to_string(),
                        detail: Some(last_error.chars().take(220).collect()),
                        ms: Some(elapsed.max(0) as u64),
                    });
                }
            }
        }

        emit(ChatEvent::Error {
            message: format!(
                "Every model attempt failed. Last error: {}",
                last_error.chars().take(300).collect::<String>()
            ),
        });
        emit(ChatEvent::Done {
            input_tokens: 0,
            output_tokens: 0,
        });
    }

    /// One non-streaming completion for surfaces that need a fragment rather
    /// than a conversation: canvas section rewrites, memory extraction.
    pub async fn complete(&self, system: &str, user: &str, max_tokens: i64) -> Result<String> {
        let routes = self.db.routing_rows()?;
        let ordered = routing::order(routes, Strategy::Balanced, "chat");
        let mut attempts: Vec<_> = ordered.iter().take(2).cloned().collect();
        if !attempts.iter().any(|route| route.keyless) {
            if let Some(free) = ordered.iter().find(|route| route.keyless) {
                attempts.push(free.clone());
            }
        }
        let attempts: Vec<_> = attempts.into_iter().take(3).collect();
        if attempts.is_empty() {
            anyhow::bail!("no model has a usable key");
        }
        let messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: system.to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: user.to_string(),
            },
        ];
        let mut last_error = String::new();
        for route in &attempts {
            let started = Instant::now();
            let mut text = String::new();
            let mut on_delta = |chunk: &str| text.push_str(chunk);
            let result = client::stream_completion(
                &self.http,
                CompletionRequest {
                    base_url: &route.base_url,
                    api_key: route.key_secret.as_deref(),
                    model: &route.model_id,
                    messages: &messages,
                    temperature: 0.3,
                    max_tokens: Some(max_tokens),
                },
                &mut on_delta,
            )
            .await;
            let elapsed = started.elapsed().as_millis() as i64;
            match result {
                Ok(stats) => {
                    let _ = self.db.record_request(
                        &route.platform,
                        &route.model_id,
                        route.key_id,
                        "ok",
                        stats.input_tokens,
                        stats.output_tokens,
                        elapsed,
                        None,
                    );
                    return Ok(text);
                }
                Err(error) => {
                    last_error = format!("{error:#}");
                    let _ = self.db.record_request(
                        &route.platform,
                        &route.model_id,
                        route.key_id,
                        "error",
                        0,
                        0,
                        elapsed,
                        Some(&last_error),
                    );
                    self.db
                        .cool_down(&route.platform, &route.model_id, route.key_id, 120);
                }
            }
        }
        anyhow::bail!("every model attempt failed: {last_error}")
    }

    fn publish_writes(
        &self,
        text: &str,
        execution: &str,
        workspace: &Workspace,
        emit: &mut (dyn FnMut(ChatEvent) + Send),
    ) {
        let blocks = artifact::extract(text);
        if blocks.is_empty() {
            return;
        }
        let batch = uuid::Uuid::new_v4().to_string();
        let mut files = Vec::new();
        let mut accepted = Vec::new();
        for block in blocks {
            if workspace.safe_path(&block.path).is_err() {
                emit(ChatEvent::Tool {
                    id: format!("write-{}", files.len()),
                    name: "workspace".to_string(),
                    status: "failed".to_string(),
                    detail: Some(format!("refused path `{}`", block.path)),
                    ms: None,
                });
                continue;
            }
            let existing = workspace.read_text(&block.path).unwrap_or_default();
            let new_lines: Vec<&str> = block.content.lines().collect();
            let removed = existing
                .lines()
                .filter(|line| !new_lines.contains(line))
                .count() as i64;
            files.push(ApprovalFile {
                path: block.path.clone(),
                added: new_lines.len() as i64,
                removed,
                preview: artifact::preview(&block.content),
            });
            accepted.push(block);
        }
        if accepted.is_empty() {
            return;
        }

        if execution == "auto" {
            let preview_dir = std::env::temp_dir().join("axo-previews");
            for block in &accepted {
                let write_result = if let Some(bytes) = crate::office::generate(&block.path, &block.content) {
                    workspace.write_bytes(&block.path, &bytes)
                } else {
                    workspace.write(&block.path, &block.content)
                };
                if let Err(error) = write_result {
                    emit(ChatEvent::Tool {
                        id: format!("write-{}", block.path),
                        name: "workspace".to_string(),
                        status: "failed".to_string(),
                        detail: Some(format!("{error:#}")),
                        ms: None,
                    });
                    continue;
                }
                let absolute = workspace.safe_path(&block.path).ok();
                let extension = block
                    .path
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let client_document = matches!(extension.as_str(), "md" | "markdown" | "pdf");
                let (frame, client_render) = if axo_verifier::is_office(&absolute.clone().unwrap_or_default()) {
                    if axo_verifier::has_soffice() {
                        let pdf_path = absolute.as_ref().and_then(|path| {
                            axo_verifier::convert_office_to_pdf(path, &preview_dir).ok()
                        });
                        let frame = pdf_path.as_ref().and_then(|path| {
                            axo_verifier::screenshot_data_url(
                                path,
                                axo_verifier::DEFAULT_WIDTH,
                                axo_verifier::DEFAULT_HEIGHT,
                                &preview_dir,
                            )
                            .ok()
                        });
                        (frame, false)
                    } else {
                        (None, true)
                    }
                } else if client_document {
                    (None, true)
                } else {
                    let frame = absolute.as_ref().and_then(|path| {
                        axo_verifier::screenshot_data_url(
                            path,
                            axo_verifier::DEFAULT_WIDTH,
                            axo_verifier::DEFAULT_HEIGHT,
                            &preview_dir,
                        )
                        .ok()
                    });
                    (frame, false)
                };
                let url = if client_render {
                    Some(format!(
                        "/api/files/manifest?path={}",
                        percent_encoding::utf8_percent_encode(&block.path, percent_encoding::NON_ALPHANUMERIC)
                    ))
                } else {
                    None
                };
                emit(ChatEvent::Artifact {
                    artifact: ArtifactPayload {
                        path: block.path.clone(),
                        title: block
                            .path
                            .rsplit('/')
                            .next()
                            .unwrap_or(&block.path)
                            .to_string(),
                        kind: kind_for(&block.path).to_string(),
                        frame,
                        client_render: if client_render { Some(true) } else { None },
                        url,
                    },
                });
            }
            return;
        }

        for block in &accepted {
            if let Err(error) = self.db.stage_write(&batch, &block.path, &block.content) {
                emit(ChatEvent::Tool {
                    id: format!("write-{}", block.path),
                    name: "workspace".to_string(),
                    status: "failed".to_string(),
                    detail: Some(format!("{error:#}")),
                    ms: None,
                });
                return;
            }
        }
        let summary = if files.len() == 1 {
            format!("Axo wants to write {}.", files[0].path)
        } else {
            format!("Axo wants to write {} files to this workspace.", files.len())
        };
        emit(ChatEvent::Approval {
            approval: ApprovalPayload {
                id: batch,
                title: if files.len() == 1 {
                    "Write one file".to_string()
                } else {
                    format!("Write {} files", files.len())
                },
                summary,
                files,
                status: "pending".to_string(),
            },
        });
    }
}

pub fn kind_for(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "html" | "htm" => "html",
        "md" | "markdown" => "markdown",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => "image",
        "pdf" => "pdf",
        "csv" | "xlsx" => "sheet",
        "pptx" | "key" => "slides",
        _ => "file",
    }
}
