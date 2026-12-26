//! SQLite schema. One writer connection (the ingest thread) and a separate reader for the API; WAL mode lets
//! them run concurrently.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

const SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS worlds (
    id TEXT PRIMARY KEY,
    state TEXT NOT NULL
);

-- One row per (world, surface, statistics kind, quality, prototype).
CREATE TABLE IF NOT EXISTS series (
    id INTEGER PRIMARY KEY,
    world TEXT NOT NULL,
    surface TEXT NOT NULL,
    kind TEXT NOT NULL,
    quality TEXT NOT NULL,
    name TEXT NOT NULL,
    UNIQUE (world, surface, kind, quality, name)
);
CREATE INDEX IF NOT EXISTS series_by_name ON series (world, kind, name);

-- Last cumulative totals seen, to turn the mod's counters into deltas.
CREATE TABLE IF NOT EXISTS counters (
    series INTEGER PRIMARY KEY REFERENCES series (id),
    input REAL NOT NULL,
    output REAL NOT NULL
);

-- Per (world, surface, kind): tick of the last flow record, and whether a full snapshot has been seen
-- since the last rollback (so counters missing from the store are known to have been zero).
CREATE TABLE IF NOT EXISTS streams (
    world TEXT NOT NULL,
    surface TEXT NOT NULL,
    kind TEXT NOT NULL,
    tick INTEGER NOT NULL,
    established INTEGER NOT NULL,
    PRIMARY KEY (world, surface, kind)
) WITHOUT ROWID;

-- Amounts per time bucket from live data. res is the bucket size in ticks; bucket is tick / res.
CREATE TABLE IF NOT EXISTS flow (
    series INTEGER NOT NULL,
    res INTEGER NOT NULL,
    bucket INTEGER NOT NULL,
    input REAL NOT NULL,
    output REAL NOT NULL,
    PRIMARY KEY (series, res, bucket)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS flow_by_time ON flow (res, bucket);

-- Same shape as flow, from the game's own history from before live data started. Replaced wholesale by
-- each backfill run, and never touched by rollbacks.
CREATE TABLE IF NOT EXISTS backfill (
    series INTEGER NOT NULL,
    res INTEGER NOT NULL,
    bucket INTEGER NOT NULL,
    input REAL NOT NULL,
    output REAL NOT NULL,
    PRIMARY KEY (series, res, bucket)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY,
    world TEXT NOT NULL,
    tick INTEGER NOT NULL,
    wall INTEGER,
    kind TEXT NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS events_by_tick ON events (world, tick);

CREATE TABLE IF NOT EXISTS evolution (
    world TEXT NOT NULL,
    surface TEXT NOT NULL,
    tick INTEGER NOT NULL,
    factor REAL NOT NULL,
    time REAL NOT NULL,
    pollution REAL NOT NULL,
    spawners REAL NOT NULL,
    PRIMARY KEY (world, surface, tick)
) WITHOUT ROWID;

-- How far each output file has been read, by path relative to the output root.
CREATE TABLE IF NOT EXISTS files (
    path TEXT PRIMARY KEY,
    offset INTEGER NOT NULL
) WITHOUT ROWID;

-- The last batch of the world's UDP stream that is stored, and whether the source being read is inside a
-- batch that was stored before.
CREATE TABLE IF NOT EXISTS packets (
    world TEXT PRIMARY KEY,
    stream TEXT NOT NULL,
    seq INTEGER NOT NULL,
    skipping INTEGER NOT NULL
) WITHOUT ROWID;
";

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("opening database {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(conn)
}

/// Open a connection for queries only; any write through it fails.
pub fn open_reader(path: &Path) -> Result<Connection> {
    let conn = open(path)?;
    conn.pragma_update(None, "query_only", true)?;
    Ok(conn)
}

/// Open and create or check the schema. Call once, from the writer, before opening readers.
pub fn open_and_migrate(path: &Path) -> Result<Connection> {
    let conn = open(path)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    match version {
        // Version 2 only added a table.
        0 | 1 => {
            conn.execute_batch(SCHEMA)?;
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        SCHEMA_VERSION => {}
        v => bail!("database {} has schema version {v}; this build supports {SCHEMA_VERSION}", path.display()),
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_schema_once_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        drop(open_and_migrate(&path).unwrap());
        let conn = open_and_migrate(&path).unwrap();
        let tables: i64 =
            conn.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table'", [], |r| r.get(0)).unwrap();
        assert_eq!(tables, 10);
    }

    #[test]
    fn refuses_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        open(&path).unwrap().pragma_update(None, "user_version", 99).unwrap();
        assert!(open_and_migrate(&path).is_err());
    }
}
