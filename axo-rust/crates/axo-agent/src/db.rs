//! SQLite storage for the FreeLLMAPI-style router: providers, models, encrypted keys,
//! requests, rate-limit usage, cooldowns, approvals and settings.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::crypto::{SecretBox, Sealed};

const SEED: &str = include_str!("../assets/models.json");

#[derive(Debug, Clone, Serialize)]
pub struct ProviderRow {
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub keyless: bool,
    pub monthly_token_budget: i64,
    pub enabled: bool,
    pub models: i64,
    pub keys: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelRow {
    pub id: i64,
    pub platform: String,
    pub model_id: String,
    pub display_name: String,
    pub intelligence_rank: i64,
    pub speed_rank: i64,
    pub context_window: Option<i64>,
    pub enabled: i64,
    pub keyless: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct KeyRow {
    pub id: i64,
    pub platform: String,
    pub label: String,
    pub status: String,
    pub enabled: i64,
    pub created_at: String,
    pub last_checked_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RouteRow {
    pub platform: String,
    pub base_url: String,
    pub model_id: String,
    pub display_name: String,
    pub intelligence_rank: i64,
    pub speed_rank: i64,
    pub keyless: bool,
    pub key_id: Option<i64>,
    pub key_secret: Option<String>,
    pub failures: i64,
}

#[derive(Debug, Clone)]
pub struct StagedWrite {
    pub id: String,
    pub batch: String,
    pub path: String,
    pub content: String,
    pub status: String,
}

pub struct Db {
    conn: Mutex<Connection>,
    secrets: SecretBox,
    pub path: PathBuf,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS providers (
  id TEXT PRIMARY KEY,
  label TEXT NOT NULL,
  base_url TEXT NOT NULL,
  keyless INTEGER NOT NULL DEFAULT 0,
  monthly_token_budget INTEGER NOT NULL DEFAULT 0,
  enabled INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS models (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  display_name TEXT NOT NULL,
  intelligence_rank INTEGER NOT NULL,
  speed_rank INTEGER NOT NULL,
  size_label TEXT NOT NULL DEFAULT '',
  context_window INTEGER,
  keyless INTEGER NOT NULL DEFAULT 0,
  supports_vision INTEGER NOT NULL DEFAULT 0,
  enabled INTEGER NOT NULL DEFAULT 1,
  UNIQUE(platform, model_id)
);
CREATE TABLE IF NOT EXISTS api_keys (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  encrypted_key TEXT NOT NULL,
  iv TEXT NOT NULL,
  auth_tag TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'unknown',
  enabled INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  last_checked_at TEXT
);
CREATE TABLE IF NOT EXISTS requests (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  key_id INTEGER,
  status TEXT NOT NULL,
  input_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  latency_ms INTEGER NOT NULL DEFAULT 0,
  error TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS rate_limit_usage (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  key_id INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('request', 'tokens')),
  tokens INTEGER NOT NULL DEFAULT 0,
  created_at_ms INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS rate_limit_cooldowns (
  platform TEXT NOT NULL,
  model_id TEXT NOT NULL,
  key_id INTEGER NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY (platform, model_id, key_id)
);
CREATE TABLE IF NOT EXISTS routing_state (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  strategy TEXT NOT NULL DEFAULT 'balanced',
  mode TEXT NOT NULL DEFAULT 'zero-setup',
  touched_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS approvals (
  id TEXT PRIMARY KEY,
  batch TEXT NOT NULL,
  path TEXT NOT NULL,
  content TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending',
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_requests_created_at ON requests(created_at);
CREATE INDEX IF NOT EXISTS idx_requests_model ON requests(platform, model_id);
CREATE INDEX IF NOT EXISTS idx_api_keys_platform ON api_keys(platform);
CREATE INDEX IF NOT EXISTS idx_approvals_batch ON approvals(batch);
CREATE INDEX IF NOT EXISTS idx_rate_limit_cooldowns_expires ON rate_limit_cooldowns(expires_at_ms);
"#;

const PROVIDERS: &[(&str, &str, &str, bool, i64)] = &[
    ("pollinations", "Pollinations", "https://text.pollinations.ai/openai", true, 0),
    ("openrouter", "OpenRouter", "https://openrouter.ai/api/v1/chat/completions", false, 2_000_000_000),
    ("groq", "Groq", "https://api.groq.com/openai/v1/chat/completions", false, 1_000_000_000),
    ("cerebras", "Cerebras", "https://api.cerebras.ai/v1/chat/completions", false, 1_000_000_000),
    ("gemini", "Google AI Studio", "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", false, 1_000_000_000),
    ("mistral", "Mistral", "https://api.mistral.ai/v1/chat/completions", false, 1_000_000_000),
    ("together", "Together", "https://api.together.xyz/v1/chat/completions", false, 1_000_000_000),
    ("nvidia", "NVIDIA NIM", "https://integrate.api.nvidia.com/v1/chat/completions", false, 1_000_000_000),
    ("custom", "Custom (BYOK)", "https://api.openai.com/v1/chat/completions", false, 1_000_000_000),
];

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.execute_batch(SCHEMA)?;
        let _ = conn.execute("ALTER TABLE api_keys ADD COLUMN base_url TEXT", []);
        let _ = conn.execute("ALTER TABLE api_keys ADD COLUMN model_id TEXT", []);
        let secrets = SecretBox::load_or_create(&path.with_file_name("axo.key"))?;
        let db = Self {
            conn: Mutex::new(conn),
            secrets,
            path: path.to_path_buf(),
        };
        db.seed()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        let _ = conn.execute("ALTER TABLE api_keys ADD COLUMN base_url TEXT", []);
        let _ = conn.execute("ALTER TABLE api_keys ADD COLUMN model_id TEXT", []);
        let dir = std::env::temp_dir().join(format!(
            "axo-agent-key-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir)?;
        let secrets = SecretBox::load_or_create(&dir.join("axo.key"))?;
        let db = Self {
            conn: Mutex::new(conn),
            secrets,
            path: dir.join("memory.db"),
        };
        db.seed()?;
        Ok(db)
    }

    fn seed(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        for (id, label, base_url, keyless, budget) in PROVIDERS {
            conn.execute(
                "INSERT INTO providers (id, label, base_url, keyless, monthly_token_budget)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET label = excluded.label,
                   base_url = excluded.base_url, keyless = excluded.keyless,
                   monthly_token_budget = excluded.monthly_token_budget",
                params![id, label, base_url, *keyless as i64, budget],
            )?;
        }
        conn.execute(
            "INSERT INTO routing_state (id, strategy, mode) VALUES (1, 'balanced', 'zero-setup')
             ON CONFLICT(id) DO NOTHING",
            [],
        )?;
        let existing: i64 = conn.query_row("SELECT COUNT(*) FROM models", [], |row| row.get(0))?;
        if existing > 0 {
            return Ok(());
        }
        let rows: Vec<serde_json::Value> = serde_json::from_str(SEED)?;
        let total = rows.len();
        let tx = conn.unchecked_transaction()?;
        for row in rows {
            tx.execute(
                "INSERT OR IGNORE INTO models
                 (platform, model_id, display_name, intelligence_rank, speed_rank,
                  size_label, context_window, keyless, supports_vision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    row["platform"].as_str().unwrap_or_default(),
                    row["model_id"].as_str().unwrap_or_default(),
                    row["display_name"].as_str().unwrap_or_default(),
                    row["intelligence_rank"].as_i64().unwrap_or(9999),
                    row["speed_rank"].as_i64().unwrap_or(9999),
                    row["size_label"].as_str().unwrap_or_default(),
                    row["context_window"].as_i64(),
                    row["keyless"].as_i64().unwrap_or(0),
                    row["supports_vision"].as_i64().unwrap_or(0),
                ],
            )?;
        }
        tx.commit()?;
        tracing::info!(models = total, "seeded the model catalog");
        Ok(())
    }

    pub fn count_models(&self) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM models WHERE enabled = 1", [], |row| {
            row.get(0)
        })
        .unwrap_or(0)
    }

    pub fn providers(&self) -> Result<Vec<ProviderRow>> {
        let conn = self.conn.lock().unwrap();
        let mut statement = conn.prepare(
            "SELECT p.id, p.label, p.base_url, p.keyless, p.monthly_token_budget, p.enabled,
                    (SELECT COUNT(*) FROM models m WHERE m.platform = p.id AND m.enabled = 1),
                    (SELECT COUNT(*) FROM api_keys k WHERE k.platform = p.id AND k.enabled = 1)
             FROM providers p ORDER BY p.keyless DESC, p.label ASC",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(ProviderRow {
                    id: row.get(0)?,
                    label: row.get(1)?,
                    base_url: row.get(2)?,
                    keyless: row.get::<_, i64>(3)? == 1,
                    monthly_token_budget: row.get(4)?,
                    enabled: row.get::<_, i64>(5)? == 1,
                    models: row.get(6)?,
                    keys: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn models(&self, limit: i64) -> Result<Vec<ModelRow>> {
        let conn = self.conn.lock().unwrap();
        let mut statement = conn.prepare(
            "SELECT id, platform, model_id, display_name, intelligence_rank, speed_rank,
                    context_window, enabled, keyless
             FROM models WHERE enabled = 1 ORDER BY intelligence_rank ASC LIMIT ?1",
        )?;
        let rows = statement
            .query_map(params![limit], |row| {
                Ok(ModelRow {
                    id: row.get(0)?,
                    platform: row.get(1)?,
                    model_id: row.get(2)?,
                    display_name: row.get(3)?,
                    intelligence_rank: row.get(4)?,
                    speed_rank: row.get(5)?,
                    context_window: row.get(6)?,
                    enabled: row.get(7)?,
                    keyless: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn add_key(
        &self,
        platform: &str,
        secret: &str,
        label: &str,
        base_url: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<KeyRow> {
        if !self.providers()?.iter().any(|provider| provider.id == platform) {
            anyhow::bail!("unknown provider `{platform}`");
        }
        if secret.trim().len() < 8 {
            anyhow::bail!("that key looks too short");
        }
        let sealed = self.secrets.seal(secret.trim())?;
        let base_url = base_url.map(str::trim).filter(|value| !value.is_empty());
        let model_id = model_id.map(str::trim).filter(|value| !value.is_empty());
        if platform == "custom" && model_id.is_none() {
            anyhow::bail!("a model id is required for a custom endpoint");
        }
        let id = {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO api_keys (platform, label, encrypted_key, iv, auth_tag, status, base_url, model_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'ready', ?6, ?7)",
                params![platform, label, sealed.ciphertext, sealed.iv, sealed.auth_tag, base_url, model_id],
            )?;
            conn.last_insert_rowid()
        };
        self.key(id)
    }

    pub fn key(&self, id: i64) -> Result<KeyRow> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, platform, label, status, enabled, created_at, last_checked_at
             FROM api_keys WHERE id = ?1",
            params![id],
            map_key,
        )
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("key {id} does not exist"))
    }

    pub fn keys(&self) -> Result<Vec<KeyRow>> {
        let conn = self.conn.lock().unwrap();
        let mut statement = conn.prepare(
            "SELECT id, platform, label, status, enabled, created_at, last_checked_at
             FROM api_keys ORDER BY id ASC",
        )?;
        let rows = statement
            .query_map([], map_key)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn remove_key(&self, id: i64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM api_keys WHERE id = ?1", params![id])? > 0)
    }
}

impl Db {
    fn decrypted_keys(&self) -> Result<HashMap<String, Vec<(i64, String)>>> {
        let rows: Vec<(i64, String, Sealed)> = {
            let conn = self.conn.lock().unwrap();
            let mut statement = conn.prepare(
                "SELECT id, platform, encrypted_key, iv, auth_tag FROM api_keys WHERE enabled = 1",
            )?;
            let collected = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        Sealed {
                            ciphertext: row.get(2)?,
                            iv: row.get(3)?,
                            auth_tag: row.get(4)?,
                        },
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            collected
        };
        let mut map: HashMap<String, Vec<(i64, String)>> = HashMap::new();
        for (id, platform, sealed) in rows {
            match self.secrets.open(&sealed) {
                Ok(secret) => map.entry(platform).or_default().push((id, secret)),
                Err(error) => tracing::warn!(%error, key_id = id, "skipping an unreadable key"),
            }
        }
        Ok(map)
    }

    pub fn routing_rows(&self) -> Result<Vec<RouteRow>> {
        let keys = self.decrypted_keys()?;
        let cooling: Vec<(String, String, i64)> = {
            let conn = self.conn.lock().unwrap();
            let mut statement = conn.prepare(
                "SELECT platform, model_id, key_id FROM rate_limit_cooldowns WHERE expires_at_ms > ?1",
            )?;
            let collected = statement
                .query_map(params![now_ms()], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            collected
        };
        let raw: Vec<(String, String, String, String, i64, i64, bool, i64)> = {
            let conn = self.conn.lock().unwrap();
            let mut statement = conn.prepare(
                "SELECT m.platform, p.base_url, m.model_id, m.display_name,
                        m.intelligence_rank, m.speed_rank, m.keyless,
                        (SELECT COUNT(*) FROM requests r
                           WHERE r.platform = m.platform AND r.model_id = m.model_id
                             AND r.status != 'ok' AND r.created_at >= datetime('now', '-1 day'))
                 FROM models m JOIN providers p ON p.id = m.platform
                 WHERE m.enabled = 1 AND p.enabled = 1
                   AND (m.keyless = 1 OR EXISTS (
                         SELECT 1 FROM api_keys k
                          WHERE k.platform = m.platform AND k.enabled = 1))
                 ORDER BY m.intelligence_rank ASC",
            )?;
            let collected = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)? == 1,
                        row.get::<_, i64>(7)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            collected
        };

        let mut routes = Vec::new();
        for (platform, base_url, model_id, display_name, intelligence, speed, keyless, failures) in raw
        {
            let is_cooling = |key_id: i64| {
                cooling.iter().any(|(cool_platform, cool_model, cool_key)| {
                    cool_platform == &platform && cool_model == &model_id && *cool_key == key_id
                })
            };
            let (key_id, key_secret) = if keyless {
                (None, None)
            } else {
                let available = keys.get(&platform).and_then(|list| {
                    list.iter()
                        .find(|(id, _)| !is_cooling(*id))
                        .map(|(id, secret)| (*id, secret.clone()))
                });
                match available {
                    Some((id, secret)) => (Some(id), Some(secret)),
                    None => continue,
                }
            };
            routes.push(RouteRow {
                platform,
                base_url,
                model_id,
                display_name,
                intelligence_rank: intelligence,
                speed_rank: speed,
                keyless,
                key_id,
                key_secret,
                failures,
            });
        }

        // BYOK: custom OpenAI-compatible endpoints are stored per key, so each
        // enabled custom key becomes its own route with its own base URL and
        // model id. Fallback to the free pool still happens via the keyless
        // pollinations routes included above.
        let custom_rows: Vec<(i64, String, String, String, String, Option<String>, Option<String>)> = {
            let conn = self.conn.lock().unwrap();
            let mut statement = conn.prepare(
                "SELECT id, platform, encrypted_key, iv, auth_tag, base_url, model_id
                 FROM api_keys WHERE platform = 'custom' AND enabled = 1",
            )?;
            let collected = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            // restructure into sealed
            let mut out = Vec::new();
            for (id, platform, ciphertext, iv, auth_tag, base_url, model_id) in collected {
                out.push((
                    id,
                    platform,
                    ciphertext,
                    iv,
                    auth_tag,
                    base_url,
                    model_id,
                ));
            }
            out
        };
        // decrypt
        for (id, _platform, ciphertext, iv, auth_tag, base_url, model_id) in custom_rows {
            let sealed = Sealed { ciphertext, iv, auth_tag };
            let secret = match self.secrets.open(&sealed) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let is_cooling = cooling
                .iter()
                .any(|(cp, _cm, ck)| cp == "custom" && *ck == id);
            if is_cooling {
                continue;
            }
            let base_url = base_url
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| {
                    self.providers()
                        .ok()
                        .and_then(|ps| ps.into_iter().find(|p| p.id == "custom").map(|p| p.base_url))
                        .unwrap_or_else(|| "https://api.openai.com/v1/chat/completions".to_string())
                });
            let model_id = model_id
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "gpt-4o-mini".to_string());
            // failure count
            let failures: i64 = {
                let conn = self.conn.lock().unwrap();
                conn.query_row(
                    "SELECT COUNT(*) FROM requests WHERE platform = 'custom' AND model_id = ?1 AND status != 'ok' AND created_at >= datetime('now', '-1 day')",
                    params![model_id],
                    |row| row.get(0),
                )
                .unwrap_or(0)
            };
            routes.push(RouteRow {
                platform: "custom".to_string(),
                base_url,
                model_id: model_id.clone(),
                display_name: model_id,
                intelligence_rank: 50,
                speed_rank: 50,
                keyless: false,
                key_id: Some(id),
                key_secret: Some(secret),
                failures,
            });
        }

        Ok(routes)
    }

    pub fn record_request(
        &self,
        platform: &str,
        model_id: &str,
        key_id: Option<i64>,
        status: &str,
        input_tokens: i64,
        output_tokens: i64,
        latency_ms: i64,
        error: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO requests (platform, model_id, key_id, status, input_tokens,
                                   output_tokens, latency_ms, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![platform, model_id, key_id, status, input_tokens, output_tokens, latency_ms, error],
        )?;
        if let Some(key_id) = key_id {
            conn.execute(
                "INSERT INTO rate_limit_usage (platform, model_id, key_id, kind, tokens, created_at_ms)
                 VALUES (?1, ?2, ?3, 'tokens', ?4, ?5)",
                params![platform, model_id, key_id, output_tokens, now_ms()],
            )?;
        }
        Ok(())
    }

    pub fn cool_down(&self, platform: &str, model_id: &str, key_id: Option<i64>, seconds: i64) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO rate_limit_cooldowns (platform, model_id, key_id, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(platform, model_id, key_id) DO UPDATE
               SET expires_at_ms = excluded.expires_at_ms",
            params![platform, model_id, key_id.unwrap_or(0), now_ms() + seconds * 1000],
        );
    }

    pub fn usage(&self) -> Result<(i64, i64)> {
        let conn = self.conn.lock().unwrap();
        let tokens: i64 = conn.query_row(
            "SELECT COALESCE(SUM(input_tokens + output_tokens), 0) FROM requests",
            [],
            |row| row.get(0),
        )?;
        let requests: i64 = conn.query_row("SELECT COUNT(*) FROM requests", [], |row| row.get(0))?;
        Ok((tokens, requests))
    }

    pub fn config(&self) -> Result<(String, String)> {
        let conn = self.conn.lock().unwrap();
        let row = conn.query_row("SELECT strategy, mode FROM routing_state WHERE id = 1", [], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        Ok(row)
    }

    pub fn set_config(&self, strategy: &str, mode: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE routing_state SET strategy = ?1, mode = ?2, touched_at = datetime('now')
             WHERE id = 1",
            params![strategy, mode],
        )?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn set_provider_endpoint(&self, id: &str, base_url: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let updated = conn.execute(
            "UPDATE providers SET base_url = ?2 WHERE id = ?1",
            params![id, base_url],
        )?;
        if updated == 0 {
            anyhow::bail!("unknown provider `{id}`");
        }
        Ok(())
    }

    pub fn cooling_platforms(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut statement = conn
            .prepare("SELECT DISTINCT platform FROM rate_limit_cooldowns WHERE expires_at_ms > ?1")?;
        let rows = statement
            .query_map(params![now_ms()], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

impl Db {
    pub fn stage_write(&self, batch: &str, path: &str, content: &str) -> Result<StagedWrite> {
        let id = uuid::Uuid::new_v4().to_string();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO approvals (id, batch, path, content, status)
                 VALUES (?1, ?2, ?3, ?4, 'pending')",
                params![id, batch, path, content],
            )?;
        }
        Ok(StagedWrite {
            id,
            batch: batch.to_string(),
            path: path.to_string(),
            content: content.to_string(),
            status: "pending".to_string(),
        })
    }

    pub fn batch(&self, batch: &str) -> Result<Vec<StagedWrite>> {
        let conn = self.conn.lock().unwrap();
        let mut statement = conn.prepare(
            "SELECT id, batch, path, content, status FROM approvals
             WHERE batch = ?1 ORDER BY created_at ASC, id ASC",
        )?;
        let rows = statement
            .query_map(params![batch], |row| {
                Ok(StagedWrite {
                    id: row.get(0)?,
                    batch: row.get(1)?,
                    path: row.get(2)?,
                    content: row.get(3)?,
                    status: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn resolve_batch(&self, batch: &str, status: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE approvals SET status = ?2 WHERE batch = ?1",
            params![batch, status],
        )?;
        Ok(())
    }
}

fn map_key(row: &rusqlite::Row<'_>) -> rusqlite::Result<KeyRow> {
    Ok(KeyRow {
        id: row.get(0)?,
        platform: row.get(1)?,
        label: row.get(2)?,
        status: row.get(3)?,
        enabled: row.get(4)?,
        created_at: row.get(5)?,
        last_checked_at: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_the_free_catalog_and_providers() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.count_models() >= 539, "catalog has {}", db.count_models());
        let providers = db.providers().unwrap();
        assert_eq!(providers.len(), 9);
        assert!(providers.iter().find(|p| p.id == "pollinations").unwrap().keyless);
        assert!(providers.iter().find(|p| p.id == "openrouter").unwrap().models > 400);
        let budget: i64 = providers.iter().map(|p| p.monthly_token_budget).sum();
        assert!(budget >= 7_000_000_000);
    }

    #[test]
    fn routes_only_to_keyless_models_in_zero_setup() {
        let db = Db::open_in_memory().unwrap();
        let routes = db.routing_rows().unwrap();
        assert!(!routes.is_empty());
        assert!(routes.iter().all(|route| route.keyless));
    }

    #[test]
    fn keys_are_encrypted_and_cool_downs_remove_routes() {
        let db = Db::open_in_memory().unwrap();
        let key = db.add_key("groq", "gsk_test_key_123456", "primary", None, None).unwrap();
        assert_eq!(key.platform, "groq");
        let stored: String = {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT encrypted_key FROM api_keys WHERE id = ?1",
                params![key.id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert!(!stored.contains("gsk_test"));

        let routes = db.routing_rows().unwrap();
        let groq = routes.iter().find(|route| route.platform == "groq").unwrap();
        assert_eq!(groq.key_secret.as_deref(), Some("gsk_test_key_123456"));

        db.cool_down("groq", &groq.model_id, groq.key_id, 60);
        assert!(db
            .routing_rows()
            .unwrap()
            .iter()
            .all(|route| !(route.platform == "groq" && route.model_id == groq.model_id)));
        assert_eq!(db.cooling_platforms().unwrap(), vec!["groq".to_string()]);
    }

    #[test]
    fn records_requests_usage_and_settings() {
        let db = Db::open_in_memory().unwrap();
        db.record_request("pollinations", "openai-fast", None, "ok", 12, 30, 420, None)
            .unwrap();
        assert_eq!(db.usage().unwrap(), (42, 1));
        db.set_setting("execution", "auto").unwrap();
        assert_eq!(db.setting("execution").unwrap().as_deref(), Some("auto"));
        db.set_config("fastest", "full").unwrap();
        assert_eq!(db.config().unwrap(), ("fastest".to_string(), "full".to_string()));
        assert!(db.remove_key(999).unwrap() == false);
    }

    #[test]
    fn stages_a_batch_of_writes_until_it_is_decided() {
        let db = Db::open_in_memory().unwrap();
        db.stage_write("batch-1", "demo/index.html", "<h1>hi</h1>").unwrap();
        db.stage_write("batch-1", "demo/notes.md", "# Notes").unwrap();
        assert_eq!(db.batch("batch-1").unwrap().len(), 2);
        db.resolve_batch("batch-1", "approved").unwrap();
        assert!(db.batch("batch-1").unwrap().iter().all(|row| row.status == "approved"));
    }

    #[test]
    fn rejects_unknown_providers_and_short_keys() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.add_key("telepathy", "abcdefghijk", "", None, None).is_err());
        assert!(db.add_key("groq", "short", "", None, None).is_err());
    }
}
