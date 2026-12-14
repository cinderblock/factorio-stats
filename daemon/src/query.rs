//! Read-side queries for the API. Live and backfilled buckets are summed together; they never overlap in
//! time because backfill is clipped to before live data started.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::state::WorldState;
use crate::tiers::Tier;

pub fn worlds(conn: &Connection) -> Result<Vec<WorldState>> {
    let mut stmt = conn.prepare_cached("SELECT state FROM worlds")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for json in rows {
        out.push(serde_json::from_str(&json?)?);
    }
    Ok(out)
}

pub fn world(conn: &Connection, id: &str) -> Result<Option<WorldState>> {
    let json: Option<String> =
        conn.prepare_cached("SELECT state FROM worlds WHERE id = ?1")?.query_row([id], |r| r.get(0)).optional()?;
    Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
}

/// Which series to sum into one.
#[derive(Debug, Clone, Copy)]
pub struct Selection<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    /// All qualities summed when absent.
    pub quality: Option<&'a str>,
    /// All surfaces summed when absent.
    pub surface: Option<&'a str>,
}

impl Selection<'_> {
    pub fn matches(&self, surface: &str, kind: &str, quality: &str, name: &str) -> bool {
        kind == self.kind
            && name == self.name
            && self.quality.is_none_or(|q| q == quality)
            && self.surface.is_none_or(|s| s == surface)
    }
}

/// `[bucket start tick, input, output]`, amounts per bucket. Empty buckets are omitted.
pub type Point = (u64, f64, f64);

/// Amounts per `tier` bucket for buckets starting in `[from, to]`.
pub fn series(conn: &Connection, world: &str, q: &Selection, tier: Tier, from: u64, to: u64) -> Result<Vec<Point>> {
    let res = tier.ticks();
    let mut stmt = conn.prepare_cached(
        "SELECT bucket, sum(input), sum(output) FROM (
             SELECT f.bucket, f.input, f.output FROM flow f JOIN series s ON s.id = f.series
             WHERE s.world = ?1 AND s.kind = ?2 AND s.name = ?3 AND (?4 IS NULL OR s.quality = ?4)
               AND (?5 IS NULL OR s.surface = ?5) AND f.res = ?6 AND f.bucket BETWEEN ?7 AND ?8
             UNION ALL
             SELECT f.bucket, f.input, f.output FROM backfill f JOIN series s ON s.id = f.series
             WHERE s.world = ?1 AND s.kind = ?2 AND s.name = ?3 AND (?4 IS NULL OR s.quality = ?4)
               AND (?5 IS NULL OR s.surface = ?5) AND f.res = ?6 AND f.bucket BETWEEN ?7 AND ?8
         ) GROUP BY bucket ORDER BY bucket",
    )?;
    let rows = stmt.query_map(
        params![world, q.kind, q.name, q.quality, q.surface, res as i64, (from / res) as i64, (to / res) as i64],
        |r| Ok((r.get::<_, i64>(0)? as u64 * res, r.get(1)?, r.get(2)?)),
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rate {
    pub surface: Option<String>,
    pub name: String,
    pub quality: String,
    /// Average per game minute over the window.
    pub input: f64,
    pub output: f64,
}

/// Average rates over the last `buckets` complete buckets of `tier` before the world's latest tick, for
/// one statistics kind, highest production first. Surfaces are summed unless one is given.
pub fn rates(
    conn: &Connection,
    state: &WorldState,
    kind: &str,
    tier: Tier,
    buckets: u64,
    surface: Option<&str>,
) -> Result<Vec<Rate>> {
    let end = tier.bucket(state.last_tick); // exclusive: the current bucket is still filling
    let start = end.saturating_sub(buckets);
    let minutes = ((end - start) * tier.ticks()) as f64 / crate::tiers::TICKS_PER_MINUTE as f64;
    if minutes == 0.0 {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT CASE WHEN ?5 IS NULL THEN NULL ELSE surface END AS surf, name, quality, sum(input), sum(output)
         FROM (
             SELECT s.surface, s.name, s.quality, f.input, f.output FROM flow f JOIN series s ON s.id = f.series
             WHERE s.world = ?1 AND s.kind = ?2 AND f.res = ?3 AND f.bucket >= ?4 AND f.bucket < ?6
               AND (?5 IS NULL OR s.surface = ?5)
             UNION ALL
             SELECT s.surface, s.name, s.quality, f.input, f.output FROM backfill f JOIN series s ON s.id = f.series
             WHERE s.world = ?1 AND s.kind = ?2 AND f.res = ?3 AND f.bucket >= ?4 AND f.bucket < ?6
               AND (?5 IS NULL OR s.surface = ?5)
         )
         GROUP BY surf, name, quality
         ORDER BY sum(input) DESC, sum(output) DESC, name",
    )?;
    let rows =
        stmt.query_map(params![state.id, kind, tier.ticks() as i64, start as i64, surface, end as i64], |r| {
            Ok(Rate {
                surface: r.get(0)?,
                name: r.get(1)?,
                quality: r.get(2)?,
                input: r.get::<_, f64>(3)? / minutes,
                output: r.get::<_, f64>(4)? / minutes,
            })
        })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CatalogEntry {
    pub kind: String,
    pub surface: String,
    pub name: String,
    pub quality: String,
}

/// Every series a world has, for pickers.
pub fn catalog(conn: &Connection, world: &str) -> Result<Vec<CatalogEntry>> {
    let mut stmt = conn.prepare_cached(
        "SELECT kind, surface, name, quality FROM series WHERE world = ?1 ORDER BY kind, name, quality, surface",
    )?;
    let rows = stmt.query_map([world], |r| {
        Ok(CatalogEntry { kind: r.get(0)?, surface: r.get(1)?, name: r.get(2)?, quality: r.get(3)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub tick: u64,
    /// Unix ms when the daemon read it live; absent for records read from a backlog.
    pub wall: Option<i64>,
    pub kind: String,
    pub data: serde_json::Value,
}

/// Most recent events first, optionally only those before `before`.
pub fn events(conn: &Connection, world: &str, limit: u32, before: Option<u64>) -> Result<Vec<Event>> {
    let mut stmt = conn.prepare_cached(
        "SELECT tick, wall, kind, data FROM events WHERE world = ?1 AND (?2 IS NULL OR tick < ?2)
         ORDER BY tick DESC, id DESC LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![world, before.map(|b| b as i64), limit], |r| {
        let data: String = r.get(3)?;
        Ok(Event {
            tick: r.get::<_, i64>(0)? as u64,
            wall: r.get(1)?,
            kind: r.get(2)?,
            data: serde_json::from_str(&data).unwrap_or(serde_json::Value::Null),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// `[tick, factor, time, pollution, spawners]`
pub type EvolutionPoint = (u64, f64, f64, f64, f64);

/// Evolution history for one surface, at most one point per `step` ticks (the last in each step).
pub fn evolution(
    conn: &Connection,
    world: &str,
    surface: &str,
    from: u64,
    to: u64,
    step: u64,
) -> Result<Vec<EvolutionPoint>> {
    let mut stmt = conn.prepare_cached(
        "SELECT tick, factor, time, pollution, spawners FROM evolution e
         WHERE world = ?1 AND surface = ?2 AND tick BETWEEN ?3 AND ?4
           AND tick = (SELECT max(tick) FROM evolution WHERE world = e.world AND surface = e.surface
                       AND tick / ?5 = e.tick / ?5 AND tick BETWEEN ?3 AND ?4)
         ORDER BY tick",
    )?;
    let rows = stmt.query_map(params![world, surface, from as i64, to as i64, step.max(1) as i64], |r| {
        Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::Ingestor;
    use crate::protocol::parse;

    fn setup() -> (tempfile::TempDir, Ingestor) {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open_and_migrate(&dir.path().join("t.db")).unwrap();
        let mut ing = Ingestor::new(conn, Default::default());
        let lines = [
            r#"{"type":"session","world":"w","ticks_played":0,"game_version":"2.1.24","mod_version":"2.0.0","seed":1,"multiplayer":true,"interval":3600,"speed":1,"tick":0}"#,
            r#"{"type":"flow","tick":0,"surface":"nauvis","kind":"item","full":true,"input":{},"output":{}}"#,
            r#"{"type":"flow","tick":0,"surface":"vulcanus","kind":"item","full":true,"input":{},"output":{}}"#,
            r#"{"type":"flow","tick":3600,"surface":"nauvis","kind":"item","full":false,"input":{"normal":{"iron-plate":60,"gear":6},"rare":{"iron-plate":1}},"output":{}}"#,
            r#"{"type":"flow","tick":3600,"surface":"vulcanus","kind":"item","full":false,"input":{"normal":{"iron-plate":120}},"output":{"normal":{"iron-plate":30}}}"#,
            r#"{"type":"flow","tick":7200,"surface":"nauvis","kind":"item","full":false,"input":{"normal":{"iron-plate":180}},"output":{}}"#,
            r#"{"type":"evolution","tick":3600,"surfaces":{"nauvis":{"factor":0.1,"time":0,"pollution":0,"spawners":0}}}"#,
            r#"{"type":"evolution","tick":7200,"surfaces":{"nauvis":{"factor":0.2,"time":0,"pollution":0,"spawners":0}}}"#,
            r#"{"type":"heartbeat","tick":7300,"ticks_played":7300,"speed":1,"paused":false,"players_online":0,"rockets_launched":0}"#,
        ];
        let records: Vec<_> = lines.iter().map(|l| parse(l).unwrap()).collect();
        ing.apply("w", &records, None).unwrap();
        (dir, ing)
    }

    fn q(surface: Option<&'static str>, quality: Option<&'static str>) -> Selection<'static> {
        Selection { kind: "item", name: "iron-plate", quality, surface }
    }

    #[test]
    fn series_sums_surfaces_and_qualities_unless_filtered() {
        let (_d, ing) = setup();
        let c = ing.connection();
        let all = u64::MAX / 2;
        assert_eq!(
            series(c, "w", &q(None, None), Tier::M1, 0, all).unwrap(),
            vec![(0, 181.0, 30.0), (3600, 120.0, 0.0)]
        );
        assert_eq!(
            series(c, "w", &q(Some("nauvis"), Some("normal")), Tier::M1, 0, all).unwrap(),
            vec![(0, 60.0, 0.0), (3600, 120.0, 0.0)]
        );
        assert_eq!(series(c, "w", &q(None, None), Tier::M1, 3600, all).unwrap(), vec![(3600, 120.0, 0.0)]);
    }

    #[test]
    fn rates_use_complete_buckets_per_minute() {
        let (_d, ing) = setup();
        let state = world(ing.connection(), "w").unwrap().unwrap();
        // last_tick 7300 -> current minute bucket 2 is excluded; buckets 0 and 1 are averaged.
        let r = rates(ing.connection(), &state, "item", Tier::M1, 2, None).unwrap();
        assert_eq!(
            r[0],
            Rate { surface: None, name: "iron-plate".into(), quality: "normal".into(), input: 150.0, output: 15.0 }
        );
        assert_eq!(r.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["iron-plate", "gear", "iron-plate"]);
        let v = rates(ing.connection(), &state, "item", Tier::M1, 2, Some("vulcanus")).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].surface.as_deref(), Some("vulcanus"));
        assert_eq!(v[0].input, 60.0);
    }

    #[test]
    fn evolution_downsamples_to_the_last_point_per_step() {
        let (_d, ing) = setup();
        let all = evolution(ing.connection(), "w", "nauvis", 0, 10_000, 1).unwrap();
        assert_eq!(all.len(), 2);
        let coarse = evolution(ing.connection(), "w", "nauvis", 0, 10_000, 100_000).unwrap();
        assert_eq!(coarse, vec![(7200, 0.2, 0.0, 0.0, 0.0)]);
    }

    #[test]
    fn catalog_lists_series() {
        let (_d, ing) = setup();
        let c = catalog(ing.connection(), "w").unwrap();
        assert_eq!(c.len(), 4);
        assert_eq!(c[0].name, "gear");
    }
}
