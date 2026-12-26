//! Applies records to the database. Single writer; every batch is one transaction that also records how far
//! the source was read (a file's offset, a UDP stream's batch number), so a crash never applies a record twice
//! or skips one.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, PoisonError, RwLock};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::json;
use tracing::{debug, info, warn};

use crate::fine::{self, FineStore};
use crate::protocol::{Backfill, Flow, PRECISIONS, Record, SAMPLES_PER_PRECISION};
use crate::state::WorldState;
use crate::tiers::{Tier, distribute};

/// Collection interval assumed before a session record says otherwise. Matches the mod's default.
pub const DEFAULT_INTERVAL: u64 = crate::tiers::TICKS_PER_MINUTE;

#[derive(Debug, Clone)]
pub struct Retention {
    /// Game ticks of 1-minute buckets to keep, counted back from the world's latest tick.
    pub minute_ticks: u64,
    /// Same for 10-minute buckets. Hour buckets are kept forever.
    pub ten_minute_ticks: u64,
}

impl Default for Retention {
    fn default() -> Self {
        Retention {
            minute_ticks: 7 * 24 * crate::tiers::TICKS_PER_HOUR,
            ten_minute_ticks: 90 * 24 * crate::tiers::TICKS_PER_HOUR,
        }
    }
}

/// Where a batch of records came from.
pub struct Source<'a> {
    /// For files: the path relative to the output root (the key in the `files` table) and the offset to
    /// store once the batch is applied. UDP batches carry their position in their `packet` record.
    pub position: Option<(&'a str, u64)>,
    /// Whether the records were written just now, i.e. the game is running.
    pub live: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Dir {
    Input,
    Output,
}

#[derive(Debug, Clone, Copy)]
struct Stream {
    tick: u64,
    established: bool,
}

/// The last batch of a UDP stream that is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub stream: String,
    pub seq: u64,
}

type SeriesKey = (String, String, String, String); // surface, kind, quality, name

/// Cached view of one world's ingest state. Dropped on any failed batch, then reloaded from the database.
struct World {
    state: WorldState,
    series: HashMap<SeriesKey, i64>,
    counters: HashMap<i64, [f64; 2]>,
    streams: HashMap<(String, String), Stream>,
    cursor: Option<Cursor>,
    /// Reading a batch that was stored before.
    skipping: bool,
}

pub struct Ingestor {
    conn: Connection,
    retention: Retention,
    worlds: HashMap<String, World>,
    pending: Pending,
    fine: Arc<RwLock<FineStore>>,
    fine_batch: fine::Batch,
}

/// Bucket additions collected during a batch, flushed before commit, keyed by (table, series, tier, bucket).
type Pending = HashMap<(Table, i64, Tier, u64), [f64; 2]>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Table {
    Flow,
    Backfill,
}

impl Table {
    fn name(self) -> &'static str {
        match self {
            Table::Flow => "flow",
            Table::Backfill => "backfill",
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl Ingestor {
    pub fn new(conn: Connection, retention: Retention) -> Self {
        Ingestor {
            conn,
            retention,
            worlds: HashMap::new(),
            pending: HashMap::new(),
            fine: Arc::default(),
            fine_batch: fine::Batch::default(),
        }
    }

    /// One-second buckets of recent live data, shared with the API.
    pub fn fine(&self) -> Arc<RwLock<FineStore>> {
        self.fine.clone()
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Stored read offset for an output file.
    pub fn offset(&self, path: &str) -> Result<u64> {
        let offset: Option<i64> =
            self.conn.query_row("SELECT offset FROM files WHERE path = ?1", [path], |r| r.get(0)).optional()?;
        Ok(offset.unwrap_or(0) as u64)
    }

    pub fn forget_file(&self, path: &str) -> Result<()> {
        self.conn.execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(())
    }

    /// Apply records for one world atomically. Returns whether anything visible changed.
    pub fn apply(&mut self, world_id: &str, records: &[Record], source: Option<Source>) -> Result<bool> {
        self.load_world(world_id)?;
        let result = self.apply_inner(world_id, records, source);
        if result.is_err() {
            self.worlds.remove(world_id);
            self.pending.clear();
            self.fine_batch.clear();
        }
        result
    }

    fn apply_inner(&mut self, world_id: &str, records: &[Record], source: Option<Source>) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let live = source.as_ref().is_some_and(|s| s.live);
        let mut world = self.worlds.remove(world_id).expect("loaded above");
        let mut changed = false;
        let mut result = Ok(());
        for record in records {
            match record {
                Record::Packet(p) => {
                    world.skipping = world.cursor.as_ref().is_some_and(|c| c.stream == p.stream && p.seq <= c.seq);
                    if !world.skipping {
                        world.cursor = Some(Cursor { stream: p.stream.clone(), seq: p.seq });
                    }
                    continue;
                }
                Record::PacketsEnd { .. } => {
                    world.skipping = false;
                    continue;
                }
                _ if world.skipping => continue,
                _ => {}
            }
            if let Err(e) = apply_record(&tx, &mut world, &mut self.pending, &mut self.fine_batch, record, live) {
                result = Err(e);
                break;
            }
            changed |= !matches!(record, Record::Unknown | Record::Segment { .. });
        }
        // Put the cache back before error handling so apply() can drop it.
        let state_json = serde_json::to_string(&world.state)?;
        let cursor = world.cursor.clone().map(|c| (c, world.skipping));
        self.worlds.insert(world_id.to_owned(), world);
        result?;
        flush(&tx, &mut self.pending)?;
        tx.execute(
            "INSERT INTO worlds (id, state) VALUES (?1, ?2) ON CONFLICT (id) DO UPDATE SET state = excluded.state",
            params![world_id, state_json],
        )?;
        if let Some((cursor, skipping)) = cursor {
            tx.execute(
                "INSERT OR REPLACE INTO packets (world, stream, seq, skipping) VALUES (?1, ?2, ?3, ?4)",
                params![world_id, cursor.stream, cursor.seq as i64, skipping],
            )?;
        }
        if let Some((path, offset)) = source.and_then(|s| s.position) {
            tx.execute(
                "INSERT INTO files (path, offset) VALUES (?1, ?2) ON CONFLICT (path) DO UPDATE SET offset = excluded.offset",
                params![path, offset as i64],
            )?;
        }
        tx.commit()?;
        let last_tick = self.worlds[world_id].state.last_tick;
        self.fine.write().unwrap_or_else(PoisonError::into_inner).apply(world_id, &mut self.fine_batch, last_tick);
        Ok(changed)
    }

    fn load_world(&mut self, id: &str) -> Result<()> {
        if self.worlds.contains_key(id) {
            return Ok(());
        }
        let state: Option<String> =
            self.conn.query_row("SELECT state FROM worlds WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        let state = match state {
            Some(json) => serde_json::from_str(&json).with_context(|| format!("stored state for world {id}"))?,
            None => WorldState::new(id),
        };
        let mut series = HashMap::new();
        let mut counters = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.surface, s.kind, s.quality, s.name, c.input, c.output
             FROM series s LEFT JOIN counters c ON c.series = s.id WHERE s.world = ?1",
        )?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let sid: i64 = row.get(0)?;
            series.insert((row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?), sid);
            let input: Option<f64> = row.get(5)?;
            let output: Option<f64> = row.get(6)?;
            if let (Some(i), Some(o)) = (input, output) {
                counters.insert(sid, [i, o]);
            }
        }
        let mut streams = HashMap::new();
        let mut stmt = self.conn.prepare("SELECT surface, kind, tick, established FROM streams WHERE world = ?1")?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let tick: i64 = row.get(2)?;
            streams.insert((row.get(0)?, row.get(1)?), Stream { tick: tick as u64, established: row.get(3)? });
        }
        let packets = self
            .conn
            .query_row("SELECT stream, seq, skipping FROM packets WHERE world = ?1", [id], |r| {
                Ok((Cursor { stream: r.get(0)?, seq: r.get::<_, i64>(1)? as u64 }, r.get(2)?))
            })
            .optional()?;
        let (cursor, skipping) = packets.map_or((None, false), |(c, s)| (Some(c), s));
        self.worlds.insert(id.to_owned(), World { state, series, counters, streams, cursor, skipping });
        Ok(())
    }

    /// Drop fine buckets older than the retention window of each world.
    pub fn prune(&self) -> Result<()> {
        let mut stmt = self.conn.prepare("SELECT id, state FROM worlds")?;
        let worlds: Vec<(String, String)> =
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        for (id, json) in worlds {
            let state: WorldState = serde_json::from_str(&json)?;
            for (tier, keep) in [(Tier::M1, self.retention.minute_ticks), (Tier::M10, self.retention.ten_minute_ticks)]
            {
                let before = tier.bucket(state.last_tick.saturating_sub(keep));
                for table in ["flow", "backfill"] {
                    let n = self.conn.execute(
                        &format!(
                            "DELETE FROM {table} WHERE res = ?1 AND bucket < ?2
                             AND series IN (SELECT id FROM series WHERE world = ?3)"
                        ),
                        params![tier.ticks() as i64, before as i64, id],
                    )?;
                    if n > 0 {
                        debug!(world = %id, ?tier, table, rows = n, "pruned");
                    }
                }
            }
        }
        Ok(())
    }

    /// The last stored batch of the world's UDP stream, if it ever had one.
    pub fn cursor(&mut self, world: &str) -> Result<Option<Cursor>> {
        self.load_world(world)?;
        Ok(self.worlds[world].cursor.clone())
    }

    /// Current state of a world, if known.
    pub fn state(&mut self, id: &str) -> Result<&WorldState> {
        self.load_world(id)?;
        Ok(&self.worlds[id].state)
    }
}

fn apply_record(
    tx: &Transaction,
    world: &mut World,
    pending: &mut Pending,
    fine: &mut fine::Batch,
    record: &Record,
    live: bool,
) -> Result<()> {
    let wall = live.then(now_ms);
    if let Record::Session(s) = record
        && world.state.live_start.is_some()
        && s.tick < world.state.last_tick
    {
        // Pending bucket additions belong to the timeline being discarded's past, which is kept, so flush
        // them before deleting anything after the rollback point.
        flush(tx, pending)?;
        fine.rewind(s.tick);
        rewind(tx, world, s.tick)?;
    }
    world.state.apply(record);
    if let Some(wall) = wall {
        world.state.last_seen = Some(wall);
    }
    let id = world.state.id.clone();
    match record {
        Record::Flow(flow) => apply_flow(tx, world, pending, fine, flow)?,
        Record::BackfillStart { id: run, .. } => {
            flush(tx, pending)?;
            let n =
                tx.execute("DELETE FROM backfill WHERE series IN (SELECT id FROM series WHERE world = ?1)", [&id])?;
            info!(world = %id, run, replaced = n, "backfill started");
        }
        Record::Backfill(b) => apply_backfill(tx, world, pending, b)?,
        Record::Evolution { tick, surfaces } => {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO evolution (world, surface, tick, factor, time, pollution, spawners)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for (surface, e) in surfaces {
                stmt.execute(params![id, surface, *tick as i64, e.factor, e.time, e.pollution, e.spawners])?;
            }
        }
        Record::Player { tick, event, name, reason } => {
            event_row(tx, &id, *tick, wall, "player", json!({ "event": event, "name": name, "reason": reason }))?;
        }
        Record::ResearchFinished { tick, name, level } => {
            event_row(tx, &id, *tick, wall, "research_finished", json!({ "name": name, "level": level }))?;
        }
        Record::RocketLaunched { tick, surface } => {
            event_row(tx, &id, *tick, wall, "rocket_launched", json!({ "surface": surface }))?;
        }
        Record::Segment { protocol, .. } if *protocol > crate::protocol::PROTOCOL => {
            warn!(world = %id, protocol, "mod uses a newer protocol; unknown records will be skipped");
        }
        _ => {}
    }
    Ok(())
}

fn event_row(
    tx: &Transaction,
    world: &str,
    tick: u64,
    wall: Option<i64>,
    kind: &str,
    data: serde_json::Value,
) -> Result<()> {
    tx.prepare_cached("INSERT INTO events (world, tick, wall, kind, data) VALUES (?1, ?2, ?3, ?4, ?5)")?
        .execute(params![world, tick as i64, wall, kind, data.to_string()])?;
    Ok(())
}

fn series_id(tx: &Transaction, world: &mut World, surface: &str, kind: &str, quality: &str, name: &str) -> Result<i64> {
    let key = (surface.to_owned(), kind.to_owned(), quality.to_owned(), name.to_owned());
    if let Some(&id) = world.series.get(&key) {
        return Ok(id);
    }
    let id: i64 = tx
        .prepare_cached(
            "INSERT INTO series (world, surface, kind, quality, name) VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
        )?
        .query_row(params![world.state.id, surface, kind, quality, name], |r| r.get(0))?;
    world.series.insert(key, id);
    Ok(id)
}

/// Queue `value`, accrued evenly over `ticks`, for every bucket of `tier` it overlaps.
fn add(pending: &mut Pending, (table, series): (Table, i64), tier: Tier, ticks: Range<u64>, dir: Dir, value: f64) {
    for (bucket, share) in distribute(ticks.start, ticks.end, value, tier.ticks()) {
        let slot = pending.entry((table, series, tier, bucket)).or_default();
        slot[dir as usize] += share;
    }
}

fn flush(tx: &Transaction, pending: &mut Pending) -> Result<()> {
    for ((table, series, tier, bucket), [input, output]) in pending.drain() {
        tx.prepare_cached(&format!(
            "INSERT INTO {} (series, res, bucket, input, output) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (series, res, bucket) DO UPDATE SET input = input + excluded.input, output = output + excluded.output",
            table.name()
        ))?
        .execute(params![series, tier.ticks() as i64, bucket as i64, input, output])?;
    }
    Ok(())
}

/// Turn cumulative counters into deltas, spread evenly over the time since the previous record of the same
/// stream. The mod only writes a counter when it changed, so all of that change happened in that window.
fn apply_flow(
    tx: &Transaction,
    world: &mut World,
    pending: &mut Pending,
    fine: &mut fine::Batch,
    flow: &Flow,
) -> Result<()> {
    let key = (flow.surface.clone(), flow.kind.clone());
    let stream = world.streams.get(&key).copied();
    let established = stream.is_some_and(|s| s.established);
    // The mod checks every stream each interval but only writes when something changed, so a change
    // happened within the last interval even if the previous record of this stream is much older.
    let since =
        stream.map_or(flow.tick, |s| s.tick.min(flow.tick)).max(flow.tick.saturating_sub(world.state.interval()));
    for (dir, counts) in [(Dir::Input, &flow.input), (Dir::Output, &flow.output)] {
        for (quality, names) in counts {
            for (name, &value) in names {
                let sid = series_id(tx, world, &flow.surface, &flow.kind, quality, name)?;
                let counter = world.counters.get(&sid).copied();
                // In an established stream, a counter never seen before was zero until now. Otherwise (first
                // contact, or the first snapshot after a rollback) the value only becomes the new baseline.
                let previous = established.then(|| counter.map_or(0.0, |c| c[dir as usize]));
                let mut totals = counter.unwrap_or([0.0, 0.0]);
                totals[dir as usize] = value;
                world.counters.insert(sid, totals);
                tx.prepare_cached(
                    "INSERT INTO counters (series, input, output) VALUES (?1, ?2, ?3)
                     ON CONFLICT (series) DO UPDATE SET input = excluded.input, output = excluded.output",
                )?
                .execute(params![sid, totals[0], totals[1]])?;
                let Some(previous) = previous else { continue };
                let delta = value - previous;
                if delta > 0.0 {
                    for tier in Tier::ALL {
                        add(pending, (Table::Flow, sid), tier, since..flow.tick, dir, delta);
                    }
                    let key = (flow.surface.clone(), flow.kind.clone(), quality.clone(), name.clone());
                    fine.add(&key, since, flow.tick, dir as usize, delta);
                } else if delta < 0.0 {
                    warn!(world = %world.state.id, surface = %flow.surface, kind = %flow.kind, name, "counter decreased without a rollback; rebaselined");
                }
            }
        }
    }
    world.streams.insert(key, Stream { tick: flow.tick, established: established || flow.full });
    tx.prepare_cached(
        "INSERT INTO streams (world, surface, kind, tick, established) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (world, surface, kind) DO UPDATE SET tick = excluded.tick, established = excluded.established",
    )?
    .execute(params![world.state.id, flow.surface, flow.kind, flow.tick as i64, established || flow.full])?;
    Ok(())
}

/// Place the game's own history before live data. Each precision only fills time the next finer precision
/// cannot reach, and nothing at or after the start of live data is used.
fn apply_backfill(tx: &Transaction, world: &mut World, pending: &mut Pending, b: &Backfill) -> Result<()> {
    let Some(level) = PRECISIONS.iter().position(|(name, _)| *name == b.precision) else {
        warn!(precision = %b.precision, "unknown backfill precision");
        return Ok(());
    };
    let mut limit = world.state.live_start.unwrap_or(b.tick).min(b.tick);
    if level > 0 {
        limit = limit.min(b.tick.saturating_sub(PRECISIONS[level - 1].1 * SAMPLES_PER_PRECISION));
    }
    let anchor = b.anchor();
    let finest = Tier::for_span(b.span);
    let sid = series_id(tx, world, &b.surface, &b.kind, &b.quality, &b.name)?;
    for (dir, samples) in [(Dir::Input, &b.input), (Dir::Output, &b.output)] {
        for (i, &value) in samples.iter().enumerate() {
            let age = (i as u64 + 1) * b.span;
            if value == 0.0 || age > anchor {
                continue;
            }
            let start = anchor - age;
            let end = (start + b.span).min(limit);
            if end <= start {
                continue;
            }
            let part = value * (end - start) as f64 / b.span as f64;
            for tier in Tier::ALL.into_iter().filter(|t| *t >= finest) {
                add(pending, (Table::Backfill, sid), tier, start..end, dir, part);
            }
        }
    }
    Ok(())
}

/// The game went back to `tick` (a server loaded an older save). Discard everything after it.
fn rewind(tx: &Transaction, world: &mut World, tick: u64) -> Result<()> {
    let id = world.state.id.clone();
    info!(world = %id, from = world.state.last_tick, to = tick, "rollback detected");
    let m1 = Tier::M1.ticks();
    // Minute buckets starting at or after the rollback point go. One straddling it is kept: its share from
    // before the rollback is real, and the next deltas restart from the new baseline anyway.
    tx.execute(
        "DELETE FROM flow WHERE res = ?1 AND bucket >= ?2 AND series IN (SELECT id FROM series WHERE world = ?3)",
        params![m1 as i64, tick.div_ceil(m1) as i64, id],
    )?;
    // Coarser buckets touching the discarded time are rebuilt from the minute buckets left.
    for tier in [Tier::M10, Tier::H1] {
        let first = tier.bucket(tick) as i64;
        tx.execute(
            "DELETE FROM flow WHERE res = ?1 AND bucket >= ?2 AND series IN (SELECT id FROM series WHERE world = ?3)",
            params![tier.ticks() as i64, first, id],
        )?;
        tx.execute(
            "INSERT INTO flow (series, res, bucket, input, output)
             SELECT f.series, ?1, f.bucket * ?2 / ?1, sum(f.input), sum(f.output)
             FROM flow f JOIN series s ON s.id = f.series
             WHERE s.world = ?3 AND f.res = ?2 AND f.bucket * ?2 / ?1 >= ?4
             GROUP BY f.series, f.bucket * ?2 / ?1",
            params![tier.ticks() as i64, m1 as i64, id, first],
        )?;
    }
    tx.execute("DELETE FROM events WHERE world = ?1 AND tick > ?2", params![id, tick as i64])?;
    tx.execute("DELETE FROM evolution WHERE world = ?1 AND tick > ?2", params![id, tick as i64])?;
    // Counters are rebaselined by the full snapshots the new session starts with.
    tx.execute("UPDATE streams SET established = 0, tick = ?2 WHERE world = ?1", params![id, tick as i64])?;
    for s in world.streams.values_mut() {
        s.established = false;
        s.tick = tick;
    }
    world.state.rewind(tick);
    Ok(())
}

#[cfg(test)]
mod tests;
