//! Axo's long-term memory: durable facts in SQLite, searchable with FTS5.
//!
//! Two writers feed it. The person can add, edit, and delete facts by hand, and
//! after each turn a deterministic extractor keeps the explicit ones ("ingat:",
//! "remember:", "I prefer ..."). Nothing here ever leaves the device.

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

pub const KINDS: [&str; 4] = ["preference", "fact", "person", "goal"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fact {
    pub id: String,
    pub body: String,
    pub kind: String,
    pub source: String,
    pub session_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extracted {
    pub body: String,
    pub kind: &'static str,
    /// True when the person said it explicitly with a memory command.
    pub explicit: bool,
}

pub struct Memory {
    db: Arc<Mutex<Connection>>,
}

impl Memory {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let connection = Connection::open(path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        Self::init(&connection)?;
        Ok(Self {
            db: Arc::new(Mutex::new(connection)),
        })
    }

    pub fn in_memory() -> Result<Self> {
        let connection = Connection::open_in_memory()?;
        Self::init(&connection)?;
        Ok(Self {
            db: Arc::new(Mutex::new(connection)),
        })
    }

    fn init(connection: &Connection) -> Result<()> {
        connection.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS facts (
               id TEXT PRIMARY KEY,
               body TEXT NOT NULL,
               kind TEXT NOT NULL,
               source TEXT NOT NULL,
               session_id TEXT,
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS facts_fts
               USING fts5(body, id UNINDEXED, tokenize = 'unicode61');",
        )?;
        Ok(())
    }

    fn index(connection: &Connection, fact: &Fact) -> Result<()> {
        connection.execute("DELETE FROM facts_fts WHERE id = ?1", params![fact.id])?;
        connection.execute(
            "INSERT INTO facts_fts (body, id) VALUES (?1, ?2)",
            params![fact.body, fact.id],
        )?;
        Ok(())
    }

    pub fn add(
        &self,
        body: &str,
        kind: &str,
        source: &str,
        session_id: Option<&str>,
    ) -> Result<Fact> {
        let body = body.trim();
        anyhow::ensure!(!body.is_empty(), "a memory needs some text");
        anyhow::ensure!(body.chars().count() <= 600, "a memory must stay under 600 characters");
        let kind = if KINDS.contains(&kind) { kind } else { "fact" };
        let now = now_secs();
        let fact = Fact {
            id: uuid::Uuid::new_v4().to_string(),
            body: body.to_string(),
            kind: kind.to_string(),
            source: source.to_string(),
            session_id: session_id.map(str::to_string),
            created_at: now,
            updated_at: now,
        };
        let connection = self.db.lock().expect("memory mutex");
        connection.execute(
            "INSERT INTO facts (id, body, kind, source, session_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                fact.id,
                fact.body,
                fact.kind,
                fact.source,
                fact.session_id,
                fact.created_at,
                fact.updated_at
            ],
        )?;
        Self::index(&connection, &fact)?;
        Ok(fact)
    }

    /// Adds a fact unless the same text is already stored.
    pub fn remember(
        &self,
        body: &str,
        kind: &str,
        source: &str,
        session_id: Option<&str>,
    ) -> Result<Option<Fact>> {
        let body = body.trim();
        if body.is_empty() {
            return Ok(None);
        }
        if self.exists(body)? {
            return Ok(None);
        }
        self.add(body, kind, source, session_id).map(Some)
    }

    pub fn exists(&self, body: &str) -> Result<bool> {
        let connection = self.db.lock().expect("memory mutex");
        let mut statement =
            connection.prepare("SELECT 1 FROM facts WHERE lower(body) = lower(?1) LIMIT 1")?;
        Ok(statement.exists(params![body.trim()])?)
    }

    pub fn list(&self, limit: i64) -> Result<Vec<Fact>> {
        let connection = self.db.lock().expect("memory mutex");
        let mut statement = connection.prepare(
            "SELECT id, body, kind, source, session_id, created_at, updated_at
             FROM facts ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = statement.query_map(params![limit.clamp(1, 500)], row_to_fact)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// FTS5 with a prefix match on the last word, so "prefer" finds
    /// "preference" while the person is still typing.
    pub fn search(&self, query: &str, limit: i64) -> Result<Vec<Fact>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.list(limit);
        }
        let words: Vec<String> = trimmed
            .split_whitespace()
            .map(|word| {
                let clean: String = word
                    .chars()
                    .filter(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                format!("\"{clean}\"*")
            })
            .filter(|word| word.len() > 3)
            .collect();
        if words.is_empty() {
            return self.list(limit);
        }
        let expression = words.join(" AND ");
        let connection = self.db.lock().expect("memory mutex");
        let mut statement = connection.prepare(
            "SELECT f.id, f.body, f.kind, f.source, f.session_id, f.created_at, f.updated_at
             FROM facts_fts s JOIN facts f ON f.id = s.id
             WHERE facts_fts MATCH ?1
             ORDER BY f.updated_at DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![expression, limit.clamp(1, 200)], row_to_fact)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn update(&self, id: &str, body: &str) -> Result<Option<Fact>> {
        let body = body.trim();
        anyhow::ensure!(!body.is_empty(), "a memory needs some text");
        let connection = self.db.lock().expect("memory mutex");
        let changed = connection.execute(
            "UPDATE facts SET body = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, body, now_secs()],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        connection.execute("DELETE FROM facts_fts WHERE id = ?1", params![id])?;
        connection.execute(
            "INSERT INTO facts_fts (body, id) VALUES (?1, ?2)",
            params![body, id],
        )?;
        drop(connection);
        self.get(id)
    }

    pub fn delete(&self, id: &str) -> Result<bool> {
        let connection = self.db.lock().expect("memory mutex");
        let removed = connection.execute("DELETE FROM facts WHERE id = ?1", params![id])?;
        connection.execute("DELETE FROM facts_fts WHERE id = ?1", params![id])?;
        Ok(removed > 0)
    }

    pub fn get(&self, id: &str) -> Result<Option<Fact>> {
        let connection = self.db.lock().expect("memory mutex");
        let mut statement = connection.prepare(
            "SELECT id, body, kind, source, session_id, created_at, updated_at
             FROM facts WHERE id = ?1",
        )?;
        let mut rows = statement.query_map(params![id], row_to_fact)?;
        Ok(rows.next().transpose()?)
    }

    pub fn count(&self) -> Result<i64> {
        let connection = self.db.lock().expect("memory mutex");
        let mut statement = connection.prepare("SELECT count(*) FROM facts")?;
        Ok(statement.query_row([], |row| row.get(0))?)
    }

    /// Store everything the extractor recognised. Returns how many are new.
    pub fn ingest(&self, text: &str, source: &str, session_id: Option<&str>) -> Result<usize> {
        let mut added = 0;
        for item in extract(text) {
            if self
                .remember(&item.body, item.kind, source, session_id)?
                .is_some()
            {
                added += 1;
            }
        }
        Ok(added)
    }

    /// A compact block for the system prompt: only what matches the turn.
    pub fn context_for(&self, query: &str, limit: i64) -> Result<Option<String>> {
        let facts = self.search(query, limit).unwrap_or_default();
        let facts = if facts.is_empty() { self.list(limit)? } else { facts };
        if facts.is_empty() {
            return Ok(None);
        }
        let mut out = String::from("What Axo already knows about this person:\n");
        for fact in facts {
            out.push_str(&format!("- [{}] {}\n", fact.kind, fact.body));
        }
        Ok(Some(out))
    }
}

fn row_to_fact(row: &rusqlite::Row<'_>) -> rusqlite::Result<Fact> {
    Ok(Fact {
        id: row.get(0)?,
        body: row.get(1)?,
        kind: row.get(2)?,
        source: row.get(3)?,
        session_id: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

const COMMANDS: [&str; 6] = ["ingat:", "ingat :", "catat:", "remember:", "remember :", "note:"];

const PATTERNS: [(&str, &str); 10] = [
    ("nama saya", "person"),
    ("panggil saya", "person"),
    ("my name is", "person"),
    ("call me", "person"),
    ("saya suka", "preference"),
    ("saya tidak suka", "preference"),
    ("saya lebih suka", "preference"),
    ("i prefer", "preference"),
    ("i don't like", "preference"),
    ("i like", "preference"),
];

/// Deterministic extraction. It only keeps what the person stated about
/// themselves; a reply's own text is never stored as a fact about them.
pub fn extract(text: &str) -> Vec<Extracted> {
    let mut found: Vec<Extracted> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches(['-', '*', '•']).trim();
        let lower = trimmed.to_lowercase();

        let command = COMMANDS
            .iter()
            .find(|command| lower.starts_with(**command));
        if let Some(command) = command {
            let body = trimmed[command.len()..].trim().trim_end_matches(['.', '!']);
            if is_useful(body) {
                push_unique(&mut found, body, "fact", true);
            }
            continue;
        }

        for (needle, kind) in PATTERNS {
            if let Some(position) = lower.find(needle) {
                let body = trimmed[position..].trim().trim_end_matches(['.', '!']);
                if is_useful(body) {
                    push_unique(&mut found, body, kind, false);
                }
                break;
            }
        }
    }
    found
}

fn is_useful(body: &str) -> bool {
    let length = body.chars().count();
    // Three words and ten characters keeps "i like it" out of long-term memory.
    (10..=300).contains(&length) && body.split_whitespace().count() >= 3
}

fn push_unique(found: &mut Vec<Extracted>, body: &str, kind: &'static str, explicit: bool) {
    let normalized = body.to_lowercase();
    if found
        .iter()
        .any(|item| item.body.to_lowercase() == normalized)
    {
        return;
    }
    found.push(Extracted {
        body: body.to_string(),
        kind,
        explicit,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_command_is_stored_verbatim() {
        let found = extract("ingat: suka kopi tanpa gula");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].body, "suka kopi tanpa gula");
        assert!(found[0].explicit);
    }

    #[test]
    fn a_preference_sentence_keeps_only_the_clause() {
        let found = extract("Halo Axo. Saya lebih suka jawaban singkat dan padat.");
        assert_eq!(
            found[0].body.to_lowercase(),
            "saya lebih suka jawaban singkat dan padat"
        );
        assert_eq!(found[0].kind, "preference");
    }

    #[test]
    fn english_names_and_preferences_are_recognised() {
        let found = extract("My name is Rani.\nI prefer bullet points.");
        let bodies: Vec<String> = found.iter().map(|item| item.body.to_lowercase()).collect();
        assert!(bodies.iter().any(|body| body == "my name is rani"));
        assert!(bodies.iter().any(|body| body == "i prefer bullet points"));
    }

    #[test]
    fn small_talk_is_not_a_memory() {
        assert!(extract("halo apa kabar").is_empty());
        assert!(extract("i like it").is_empty());
    }

    #[test]
    fn duplicates_collapse() {
        let found = extract("ingat: proyek Lyn sedang berjalan\n- ingat: proyek Lyn sedang berjalan");
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn facts_round_trip_and_search() {
        let memory = Memory::in_memory().expect("memory");
        let fact = memory
            .add("suka kopi tanpa gula", "preference", "chat", Some("s1"))
            .expect("add");
        assert_eq!(memory.count().unwrap(), 1);
        let hits = memory.search("kopi", 10).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, fact.id);
        let edited = memory.update(&fact.id, "suka teh tanpa gula").unwrap().unwrap();
        assert_eq!(edited.body, "suka teh tanpa gula");
        assert!(memory.search("kopi", 10).unwrap().is_empty());
        assert!(memory.search("teh", 10).unwrap().len() == 1);
        assert!(memory.delete(&fact.id).unwrap());
        assert_eq!(memory.count().unwrap(), 0);
    }

    #[test]
    fn the_same_text_is_not_stored_twice() {
        let memory = Memory::in_memory().expect("memory");
        assert!(memory
            .remember("nama saya Rani", "person", "chat", None)
            .unwrap()
            .is_some());
        assert!(memory
            .remember("Nama saya Rani", "person", "chat", None)
            .unwrap()
            .is_none());
        assert_eq!(memory.count().unwrap(), 1);
    }

    #[test]
    fn the_prompt_block_lists_matching_facts() {
        let memory = Memory::in_memory().expect("memory");
        memory
            .add("suka jawaban singkat", "preference", "chat", None)
            .unwrap();
        let block = memory
            .context_for("jawaban", 5)
            .unwrap()
            .expect("context");
        assert!(block.contains("[preference] suka jawaban singkat"));
    }
}
