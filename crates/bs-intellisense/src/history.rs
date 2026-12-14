//! @file `history.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `SQLite` `WAL` + `FTS5` persistent command block store (`docs/SPEC.md` section 3).
//!
//! @since 13/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::IntellisenseError;

// ---------- CONSTANTS
/// Maximum `output_preview` bytes indexed in `SQLite` `FTS5` (`16 KiB` per `SPEC.md`).
const MAX_PREVIEW_BYTES: usize = 16 * 1024;

/// DDL initializing `WAL`, `command_blocks`, and `command_fts` sync triggers.
const SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS command_blocks (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id      TEXT NOT NULL,
    ts_start        INTEGER NOT NULL,
    duration_ms     INTEGER NOT NULL,
    backend         TEXT NOT NULL,
    cwd             TEXT NOT NULL,
    git_branch      TEXT,
    command_text    TEXT NOT NULL,
    exit_code       INTEGER NOT NULL,
    output_preview  TEXT
);

CREATE VIRTUAL TABLE IF NOT EXISTS command_fts
USING fts5(command_text, output_preview, content='command_blocks', content_rowid='id');

CREATE TRIGGER IF NOT EXISTS command_blocks_ai AFTER INSERT ON command_blocks BEGIN
    INSERT INTO command_fts(rowid, command_text, output_preview)
    VALUES (new.id, new.command_text, new.output_preview);
END;

CREATE TRIGGER IF NOT EXISTS command_blocks_ad AFTER DELETE ON command_blocks BEGIN
    INSERT INTO command_fts(command_fts, rowid, command_text, output_preview)
    VALUES ('delete', old.id, old.command_text, old.output_preview);
END;
";

// ---------- TYPES
/// Stored command block row returned from [`HistoryStore`] queries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryEntry {
    /// Database row identifier.
    pub id: i64,
    /// Session identifier.
    pub session_id: String,
    /// Start timestamp in Unix milliseconds.
    pub ts_start: i64,
    /// Execution duration in milliseconds.
    pub duration_ms: i64,
    /// Canonical backend tag (`pwsh`, `wsl:ubuntu`, `cmd`, `bash`).
    pub backend: String,
    /// Working directory when executed.
    pub cwd: String,
    /// Git branch at execution time, if known.
    pub git_branch: Option<String>,
    /// Command line text.
    pub command_text: String,
    /// Process exit code.
    pub exit_code: i32,
    /// First `16 KiB` of output.
    pub output_preview: Option<String>,
}

/// Borrowed record inserted into [`HistoryStore::record_block`].
#[derive(Clone, Copy, Debug)]
pub struct NewBlockRecord<'a> {
    /// Session identifier.
    pub session_id: &'a str,
    /// Start timestamp in Unix milliseconds.
    pub ts_start: i64,
    /// Execution duration in milliseconds.
    pub duration_ms: i64,
    /// Canonical backend tag.
    pub backend: &'a str,
    /// Working directory.
    pub cwd: &'a str,
    /// Optional Git branch.
    pub git_branch: Option<&'a str>,
    /// Executed command string.
    pub command_text: &'a str,
    /// Process exit code.
    pub exit_code: i32,
    /// Raw output text (truncated safely to `16 KiB`).
    pub output_preview: &'a str,
}

/// Local `SQLite` `WAL` + `FTS5` history database handle.
pub struct HistoryStore {
    conn: Connection,
}

// ---------- METHODS
impl HistoryStore {
    /// Returns the default platform database path (`%LOCALAPPDATA%\BeaudyShell\history.db`).
    #[must_use]
    pub fn default_db_path() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("BeaudyShell")
            .join("history.db")
    }

    /// Opens or creates the `SQLite` database at `path` with `WAL` journaling enabled.
    ///
    /// # Errors
    /// Returns [`IntellisenseError`] if directory creation or schema setup fails.
    pub fn open(path: &Path) -> Result<Self, IntellisenseError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| IntellisenseError::Io {
                context: "creating history database directory",
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self { conn })
    }

    /// Opens an isolated in-memory `SQLite` database (primarily for deterministic unit tests).
    ///
    /// # Errors
    /// Returns [`IntellisenseError`] if schema initialization fails.
    pub fn open_in_memory() -> Result<Self, IntellisenseError> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self { conn })
    }

    /// Inserts a finished command block and updates the `FTS5` index.
    ///
    /// # Errors
    /// Returns [`IntellisenseError::Database`] if the insert statement fails.
    pub fn record_block(&self, rec: &NewBlockRecord<'_>) -> Result<i64, IntellisenseError> {
        let preview = truncate_utf8(rec.output_preview, MAX_PREVIEW_BYTES);
        self.conn.execute(
            "INSERT INTO command_blocks
             (session_id, ts_start, duration_ms, backend, cwd, git_branch,
              command_text, exit_code, output_preview)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                rec.session_id,
                rec.ts_start,
                rec.duration_ms,
                rec.backend,
                rec.cwd,
                rec.git_branch,
                rec.command_text,
                rec.exit_code,
                preview,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Searches past commands and output previews via `SQLite` `FTS5`.
    ///
    /// # Errors
    /// Returns [`IntellisenseError::Database`] if the query fails.
    pub fn search_fts(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, IntellisenseError> {
        let sanitized = sanitize_fts_query(query);
        if sanitized.is_empty() {
            return self.recent(limit);
        }

        let limit_i64 = i64::try_from(limit).unwrap_or(20);
        let mut stmt = self.conn.prepare(
            "SELECT b.id, b.session_id, b.ts_start, b.duration_ms, b.backend, b.cwd,
                    b.git_branch, b.command_text, b.exit_code, b.output_preview
             FROM command_blocks b
             JOIN command_fts f ON f.rowid = b.id
             WHERE command_fts MATCH ?1
             ORDER BY b.ts_start DESC
             LIMIT ?2",
        )?;

        let rows = stmt.query_map(params![sanitized, limit_i64], map_history_row)?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row?);
        }
        Ok(entries)
    }

    /// Returns the most recent command matching `prefix` for inline ghost completion.
    ///
    /// # Errors
    /// Returns [`IntellisenseError::Database`] if the lookup fails.
    pub fn ghost_suggestion(
        &self,
        prefix: &str,
        backend: Option<&str>,
    ) -> Result<Option<String>, IntellisenseError> {
        if prefix.trim().is_empty() {
            return Ok(None);
        }
        let like_pattern = format!("{}%", escape_like(prefix));
        if let Some(b) = backend {
            self.conn
                .query_row(
                    "SELECT command_text FROM command_blocks
                     WHERE backend = ?1 AND command_text LIKE ?2 ESCAPE '\\'
                     ORDER BY ts_start DESC LIMIT 1",
                    params![b, like_pattern],
                    |row| row.get(0),
                )
                .optional()
                .map_err(Into::into)
        } else {
            self.conn
                .query_row(
                    "SELECT command_text FROM command_blocks
                     WHERE command_text LIKE ?1 ESCAPE '\\'
                     ORDER BY ts_start DESC LIMIT 1",
                    params![like_pattern],
                    |row| row.get(0),
                )
                .optional()
                .map_err(Into::into)
        }
    }

    /// Returns up to `limit` distinct recent commands ordered newest-first for `Up`/`Down` cycling.
    ///
    /// # Errors
    /// Returns [`IntellisenseError::Database`] if the query fails.
    pub fn recent_commands(&self, limit: usize) -> Result<Vec<String>, IntellisenseError> {
        let limit_i64 = i64::try_from(limit).unwrap_or(200);
        let mut stmt = self.conn.prepare(
            "SELECT command_text
             FROM command_blocks
             GROUP BY command_text
             ORDER BY MAX(id) DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit_i64], |row| row.get(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Returns the most recent `limit` recorded command blocks.
    ///
    /// # Errors
    /// Returns [`IntellisenseError::Database`] if the query fails.
    pub fn recent(&self, limit: usize) -> Result<Vec<HistoryEntry>, IntellisenseError> {
        let limit_i64 = i64::try_from(limit).unwrap_or(20);
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, ts_start, duration_ms, backend, cwd,
                    git_branch, command_text, exit_code, output_preview
             FROM command_blocks
             ORDER BY ts_start DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit_i64], map_history_row)?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row?);
        }
        Ok(entries)
    }
}

// ---------- FUNCTIONS
/// Maps a `rusqlite::Row` into [`HistoryEntry`].
fn map_history_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryEntry> {
    Ok(HistoryEntry {
        id: row.get(0)?,
        session_id: row.get(1)?,
        ts_start: row.get(2)?,
        duration_ms: row.get(3)?,
        backend: row.get(4)?,
        cwd: row.get(5)?,
        git_branch: row.get(6)?,
        command_text: row.get(7)?,
        exit_code: row.get(8)?,
        output_preview: row.get(9)?,
    })
}

/// Truncates `text` cleanly at a `UTF-8` character boundary within `max_bytes`.
fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or("")
}

/// Quotes arbitrary user search words so `FTS5` punctuation never causes syntax errors.
fn sanitize_fts_query(query: &str) -> String {
    query
        .split_whitespace()
        .map(|tok| {
            let clean: String = tok.chars().filter(|&c| c != '"').collect();
            format!("\"{clean}\"*")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Escapes `SQL` `LIKE` wildcards (`%`, `_`, `\`).
fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{HistoryStore, NewBlockRecord};

    // HAPPY PATH
    #[test]
    fn records_and_searches_command_blocks_via_fts5() -> Result<(), Box<dyn std::error::Error>> {
        let store = HistoryStore::open_in_memory()?;
        let _ = store.record_block(&NewBlockRecord {
            session_id: "s1",
            ts_start: 100,
            duration_ms: 184,
            backend: "wsl:ubuntu",
            cwd: "/home/joao/beaudyshell",
            git_branch: Some("main"),
            command_text: "cargo check --workspace",
            exit_code: 0,
            output_preview: "Finished dev target(s) in 0.18s",
        })?;

        let matches = store.search_fts("Finished", 10)?;
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].command_text, "cargo check --workspace");

        let ghost = store.ghost_suggestion("cargo ch", Some("wsl:ubuntu"))?;
        assert_eq!(ghost.as_deref(), Some("cargo check --workspace"));

        let recent = store.recent_commands(10)?;
        assert_eq!(recent, vec![String::from("cargo check --workspace")]);
        Ok(())
    }
}
