//! The control database: tokens, the audit log and read offsets of the control mod's output. Kept apart from the
//! statistics database, so rollbacks and backfills there never touch the audit log.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::Value;

const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS tokens (
    name TEXT PRIMARY KEY,
    hash TEXT NOT NULL UNIQUE,
    role TEXT NOT NULL,
    actions TEXT,
    created_ms INTEGER NOT NULL,
    revoked_ms INTEGER
);

-- Append-only: one row per thing that happened to a request (received, denied, acknowledged by the game, result
-- from the game's output, ...). Rows are never updated or deleted.
CREATE TABLE IF NOT EXISTS audit (
    id INTEGER PRIMARY KEY,
    at_ms INTEGER NOT NULL,
    request_id TEXT NOT NULL,
    principal TEXT NOT NULL,
    client TEXT,
    action TEXT NOT NULL,
    kind TEXT NOT NULL,
    detail TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS audit_by_request ON audit (request_id);
CREATE INDEX IF NOT EXISTS audit_by_principal ON audit (principal, id);

CREATE TABLE IF NOT EXISTS files (
    path TEXT PRIMARY KEY,
    offset INTEGER NOT NULL
);

-- The daemon's view of the game (control::view::GameView as JSON), saved with the offsets it was built from.
CREATE TABLE IF NOT EXISTS view (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    json TEXT NOT NULL
);
";

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(conn)
}

pub fn open_and_migrate(path: &Path) -> Result<Connection> {
    let conn = open(path)?;
    migrate(&conn)?;
    Ok(conn)
}

pub fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        bail!("control database schema {version} is newer than this daemon ({SCHEMA_VERSION})");
    }
    conn.execute_batch(SCHEMA)?;
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

/// Who did what, for an audit row.
pub struct Who<'a> {
    pub request_id: &'a str,
    pub principal: &'a str,
    pub client: Option<&'a str>,
    pub action: &'a str,
}

pub fn audit(conn: &Connection, who: &Who, kind: &str, detail: &Value) -> Result<()> {
    conn.execute(
        "INSERT INTO audit (at_ms, request_id, principal, client, action, kind, detail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![super::auth::now_ms(), who.request_id, who.principal, who.client, who.action, kind, detail.to_string()],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AuditRow {
    pub id: i64,
    pub at_ms: i64,
    pub request_id: String,
    pub principal: String,
    pub client: Option<String>,
    pub action: String,
    pub kind: String,
    pub detail: Value,
}

/// Audit rows, newest first: all of them, one principal's, or one request's.
pub fn audit_rows(
    conn: &Connection,
    principal: Option<&str>,
    request_id: Option<&str>,
    limit: u32,
) -> Result<Vec<AuditRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, at_ms, request_id, principal, client, action, kind, detail FROM audit
         WHERE (?1 IS NULL OR principal = ?1) AND (?2 IS NULL OR request_id = ?2)
         ORDER BY id DESC LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![principal, request_id, limit], |r| {
        let detail: String = r.get(7)?;
        Ok(AuditRow {
            id: r.get(0)?,
            at_ms: r.get(1)?,
            request_id: r.get(2)?,
            principal: r.get(3)?,
            client: r.get(4)?,
            action: r.get(5)?,
            kind: r.get(6)?,
            detail: serde_json::from_str(&detail).unwrap_or(Value::String(detail)),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
