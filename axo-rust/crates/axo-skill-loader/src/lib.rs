//! The Axo skill registry: a SQLite FTS5 index over public skill and MCP sources.

pub mod fetch;
pub mod ingest;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct SkillEntry {
    pub id: i64,
    pub name: String,
    pub source: String,
    pub category: String,
    pub summary: String,
    pub url: String,
    pub install: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub total: i64,
    pub took_ms: f64,
    pub query: String,
    pub entries: Vec<SkillEntry>,
}

pub struct Registry {
    conn: Mutex<Connection>,
    path: PathBuf,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS skills (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  source TEXT NOT NULL,
  category TEXT NOT NULL DEFAULT 'skill',
  summary TEXT NOT NULL DEFAULT '',
  url TEXT NOT NULL DEFAULT '',
  install TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL DEFAULT '',
  fetched INTEGER NOT NULL DEFAULT 0,
  UNIQUE(name, source)
);
-- Contentless index: ranking reads only the index, and deletes go by rowid.
CREATE VIRTUAL TABLE IF NOT EXISTS skills_fts USING fts5(
  name, summary, body, source, category,
  content='', contentless_delete=1, tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS skills_ai AFTER INSERT ON skills BEGIN
  INSERT INTO skills_fts(rowid, name, summary, body, source, category)
  VALUES (new.id, new.name, new.summary, new.body, new.source, new.category);
END;
CREATE TRIGGER IF NOT EXISTS skills_ad AFTER DELETE ON skills BEGIN
  DELETE FROM skills_fts WHERE rowid = old.id;
END;
CREATE TRIGGER IF NOT EXISTS skills_au AFTER UPDATE ON skills BEGIN
  DELETE FROM skills_fts WHERE rowid = old.id;
  INSERT INTO skills_fts(rowid, name, summary, body, source, category)
  VALUES (new.id, new.name, new.summary, new.body, new.source, new.category);
END;
CREATE TABLE IF NOT EXISTS ingest_state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_skills_source ON skills(source);
CREATE INDEX IF NOT EXISTS idx_skills_fetched ON skills(fetched);
"#;

impl Registry {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: path.to_path_buf(),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: PathBuf::from(":memory:"),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Borrowed connection for bulk work such as the latency benchmark.
    pub fn connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap()
    }

    pub fn count(&self) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM skills", [], |row| row.get(0))
            .unwrap_or(0)
    }

    pub fn sources(&self) -> Vec<(String, i64)> {
        let conn = self.conn.lock().unwrap();
        let mut statement = match conn.prepare(
            "SELECT source, COUNT(*) FROM skills GROUP BY source ORDER BY COUNT(*) DESC",
        ) {
            Ok(statement) => statement,
            Err(_) => return Vec::new(),
        };
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map(|rows| rows.filter_map(|row| row.ok()).collect())
            .unwrap_or_default()
    }

    pub fn upsert(&self, name: &str, source: &str, category: &str, summary: &str, url: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO skills (name, source, category, summary, url)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(name, source) DO UPDATE SET
               summary = CASE WHEN excluded.summary = '' THEN skills.summary ELSE excluded.summary END,
               url = CASE WHEN excluded.url = '' THEN skills.url ELSE excluded.url END",
            params![name, source, category, summary, url],
        )
        .map(|changed| changed > 0)
        .unwrap_or(false)
    }

    /// Collapses rows repeated under a renamed or mirrored source, keeping the
    /// oldest entry so search does not return the same skill twice.
    pub fn dedupe(&self) -> usize {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM skills WHERE id NOT IN (
                 SELECT MIN(id) FROM skills GROUP BY lower(name), lower(summary)
             )",
            [],
        )
        .unwrap_or(0)
    }

    pub fn set_body(&self, name: &str, source: &str, body: &str) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "UPDATE skills SET body = ?3, fetched = 1 WHERE name = ?1 AND source = ?2",
            params![name, source, body],
        );
    }

    pub fn pending_bodies(&self, limit: i64) -> Vec<(String, String, String)> {
        let conn = self.conn.lock().unwrap();
        let mut statement = match conn.prepare(
            "SELECT name, source, url FROM skills WHERE fetched = 0 AND url != ''
             ORDER BY id ASC LIMIT ?1",
        ) {
            Ok(statement) => statement,
            Err(_) => return Vec::new(),
        };
        statement
            .query_map(params![limit], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map(|rows| rows.filter_map(|row| row.ok()).collect())
            .unwrap_or_default()
    }

    /// FTS5 prefix search. The query is rebuilt from word tokens so punctuation
    /// in a question can never turn into FTS syntax.
    pub fn search(&self, query: &str, limit: i64) -> Result<SearchResult> {
        let started = Instant::now();
        let terms = tokens(query);
        let total = self.count();
        if terms.is_empty() {
            return Ok(SearchResult {
                total,
                took_ms: started.elapsed().as_secs_f64() * 1000.0,
                query: query.to_string(),
                entries: Vec::new(),
            });
        }
        let conn = self.conn.lock().unwrap();
        let capped = limit.clamp(1, 50);
        let run = |expression: &str| -> Result<Vec<SkillEntry>> {
            let mut statement = conn.prepare(
                "SELECT s.id, s.name, s.source, s.category, s.summary, s.url, s.install
                 FROM (SELECT rowid AS rid, rank FROM skills_fts
                        WHERE skills_fts MATCH ?1 ORDER BY rank LIMIT ?2) f
                 JOIN skills s ON s.id = f.rid
                 ORDER BY f.rank",
            )?;
            let entries = statement
                .query_map(params![expression, capped], |row| {
                    Ok(SkillEntry {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        source: row.get(2)?,
                        category: row.get(3)?,
                        summary: row.get(4)?,
                        url: row.get(5)?,
                        install: row.get(6)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(entries)
        };
        let and_expression = terms
            .iter()
            .map(|term| format!("\"{}\"*", term.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" AND ");
        let mut entries = run(&and_expression)?;
        if entries.is_empty() {
            // A long natural request almost never contains every word in one
            // skill entry. Fall back to matching any meaningful term so the
            // model still receives relevant skills for the turn.
            let meaningful: Vec<&String> = terms
                .iter()
                .filter(|term| !is_stopword(term))
                .collect();
            if !meaningful.is_empty() {
                let or_expression = meaningful
                    .iter()
                    .map(|term| format!("\"{}\"*", term.replace('"', "")))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                entries = run(&or_expression)?;
            }
        }
        Ok(SearchResult {
            total,
            took_ms: started.elapsed().as_secs_f64() * 1000.0,
            query: query.to_string(),
            entries,
        })
    }

    /// A compact block for the system prompt: at most `limit` matches.
    pub fn context_for(&self, query: &str, limit: i64) -> Option<String> {
        let result = self.search(query, limit).ok()?;
        if result.entries.is_empty() {
            return None;
        }
        let mut block = String::from("Retrieved skills:\n");
        for entry in result.entries {
            block.push_str(&format!(
                "- {} [{}] {} — {}\n",
                entry.name,
                entry.category,
                entry.source,
                entry.summary.chars().take(180).collect::<String>()
            ));
        }
        Some(block)
    }
}

pub fn tokens(query: &str) -> Vec<String> {
    query
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| word.chars().count() >= 2)
        .map(|word| word.to_lowercase())
        .take(24)
        .collect()
}

fn is_stopword(word: &str) -> bool {
    matches!(
        word,
        "yang" | "dan" | "di" | "ke" | "dari" | "untuk" | "dengan" | "pada"
            | "dalam" | "ini" | "itu" | "atau" | "juga" | "akan" | "saya" | "kami"
            | "kita" | "kamu" | "anda" | "buat" | "bikin" | "tolong" | "mohon"
            | "sebagai" | "supaya" | "agar" | "bisa" | "dapat" | "ada" | "adalah"
            | "sudah" | "belum" | "lebih" | "para" | "sebuah" | "secara" | "tentang"
            | "the" | "and" | "for" | "with" | "that" | "this" | "from" | "into"
            | "your" | "you" | "are" | "was" | "were" | "have" | "has" | "how"
            | "what" | "when" | "where" | "which" | "please" | "make" | "create"
            | "use" | "using" | "about" | "can" | "will" | "our" | "their" | "its"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_and_searches_skills() {
        let registry = Registry::open_in_memory().unwrap();
        assert!(registry.upsert(
            "pdf",
            "anthropics/skills",
            "document-skills",
            "Process PDF files: extract text, fill forms, merge documents.",
            "https://github.com/anthropics/skills/tree/main/document-skills/pdf"
        ));
        registry.upsert(
            "spreadsheet",
            "anthropics/skills",
            "document-skills",
            "Create and edit spreadsheets with formulas.",
            "",
        );
        let result = registry.search("fill pdf form", 5).unwrap();
        assert_eq!(result.total, 2);
        assert_eq!(result.entries[0].name, "pdf");
        assert!(result.took_ms < 10.0, "search took {} ms", result.took_ms);
        assert!(registry.context_for("formulas", 5).unwrap().contains("spreadsheet"));
        assert!(registry.context_for("!!!", 5).is_none());
    }

    #[test]
    fn upserts_update_instead_of_duplicating() {
        let registry = Registry::open_in_memory().unwrap();
        registry.upsert("docx", "anthropics/skills", "document-skills", "", "");
        registry.upsert("docx", "anthropics/skills", "document-skills", "Word documents", "");
        assert_eq!(registry.count(), 1);
        assert_eq!(registry.search("word", 5).unwrap().entries[0].summary, "Word documents");
    }

    #[test]
    fn strips_punctuation_from_the_query() {
        assert_eq!(tokens("How do I fill a PDF? (forms)"), vec!["how", "do", "fill", "pdf", "forms"]);
        assert!(tokens("!! ?? ..").is_empty());
    }

    #[test]
    fn long_requests_still_retrieve_a_relevant_skill() {
        let registry = Registry::open_in_memory().unwrap();
        registry.upsert(
            "docx",
            "anthropics/skills",
            "document-skills",
            "Create and edit Word documents with tracked changes.",
            "",
        );
        registry.upsert(
            "pdf",
            "anthropics/skills",
            "document-skills",
            "Process PDF files and extract text.",
            "",
        );
        let block = registry
            .context_for(
                "Kita mulai proyek jangka panjang NusantaraCare. Buat proposal teknis untuk investor dan simpan sebagai docs/proposal.docx.",
                5,
            )
            .expect("skills for a natural request");
        assert!(block.contains("docx"), "{block}");
        assert!(registry.context_for("yang dan di ke dari", 5).is_none());
    }

    #[test]
    fn tracks_sources_and_pending_bodies() {
        let registry = Registry::open_in_memory().unwrap();
        registry.upsert("a", "repo/one", "skill", "", "https://example.test/a");
        registry.upsert("b", "repo/one", "skill", "", "");
        assert_eq!(registry.sources(), vec![("repo/one".to_string(), 2)]);
        let pending = registry.pending_bodies(10);
        assert_eq!(pending.len(), 1);
        registry.set_body("a", "repo/one", "full text");
        assert!(registry.pending_bodies(10).is_empty());
    }
}
