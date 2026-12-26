use super::*;
use crate::protocol::parse;
use tempfile::TempDir;

const W: &str = "w";

fn ingestor() -> (TempDir, Ingestor) {
    ingestor_with(Retention::default())
}

fn ingestor_with(retention: Retention) -> (TempDir, Ingestor) {
    let dir = tempfile::tempdir().unwrap();
    let conn = crate::db::open_and_migrate(&dir.path().join("t.db")).unwrap();
    (dir, Ingestor::new(conn, retention))
}

fn feed(ing: &mut Ingestor, lines: &[String]) {
    let records: Vec<Record> = lines.iter().map(|l| parse(l).unwrap()).collect();
    ing.apply(W, &records, None).unwrap();
}

fn session(tick: u64) -> String {
    format!(
        r#"{{"type":"session","world":"w","ticks_played":{tick},"game_version":"2.1.24","mod_version":"2.0.0","seed":1,"multiplayer":true,"interval":3600,"speed":1,"tick":{tick}}}"#
    )
}

fn flow(tick: u64, full: bool, iron_in: Option<f64>, iron_out: Option<f64>) -> String {
    let side = |v: Option<f64>| v.map_or("{}".to_owned(), |v| format!(r#"{{"normal":{{"iron-plate":{v}}}}}"#));
    format!(
        r#"{{"type":"flow","tick":{tick},"surface":"nauvis","kind":"item","full":{full},"input":{},"output":{}}}"#,
        side(iron_in),
        side(iron_out)
    )
}

/// (bucket, input, output) rows of a table for iron-plate at a tier.
fn rows(ing: &Ingestor, table: &str, tier: Tier) -> Vec<(i64, f64, f64)> {
    let mut stmt = ing
        .connection()
        .prepare(&format!(
            "SELECT f.bucket, f.input, f.output FROM {table} f JOIN series s ON s.id = f.series
             WHERE s.name = 'iron-plate' AND f.res = ?1 ORDER BY f.bucket"
        ))
        .unwrap();
    stmt.query_map([tier.ticks() as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .map(|(b, i, o): (i64, f64, f64)| (b, round(i), round(o)))
        .collect()
}

fn round(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

fn total(rows: &[(i64, f64, f64)]) -> (f64, f64) {
    rows.iter().fold((0.0, 0.0), |(a, b), r| (a + r.1, b + r.2))
}

#[test]
fn first_snapshot_is_a_baseline_then_deltas_accumulate() {
    let (_d, mut ing) = ingestor();
    feed(&mut ing, &[session(0), flow(0, true, Some(100.0), None)]);
    assert!(rows(&ing, "flow", Tier::M1).is_empty(), "a baseline is not production");
    feed(&mut ing, &[flow(3600, false, Some(160.0), Some(5.0))]);
    assert_eq!(rows(&ing, "flow", Tier::M1), vec![(0, 60.0, 5.0)]);
    assert_eq!(rows(&ing, "flow", Tier::M10), vec![(0, 60.0, 5.0)]);
    assert_eq!(rows(&ing, "flow", Tier::H1), vec![(0, 60.0, 5.0)]);
}

#[test]
fn deltas_spread_over_the_time_since_the_last_record() {
    let (_d, mut ing) = ingestor();
    feed(&mut ing, &[session(1800), flow(1800, true, Some(0.0), None), flow(5400, false, Some(120.0), None)]);
    assert_eq!(rows(&ing, "flow", Tier::M1), vec![(0, 60.0, 0.0), (1, 60.0, 0.0)]);
}

#[test]
fn quiet_streams_attribute_a_change_to_the_last_interval_only() {
    let (_d, mut ing) = ingestor();
    // Nothing changed for ten minutes, so the mod wrote nothing; then 30 plates appear.
    feed(&mut ing, &[session(0), flow(0, true, Some(0.0), None), flow(36000, false, Some(30.0), None)]);
    assert_eq!(rows(&ing, "flow", Tier::M1), vec![(9, 30.0, 0.0)]);
}

#[test]
fn counter_first_seen_in_an_established_stream_counts_from_zero() {
    let (_d, mut ing) = ingestor();
    feed(&mut ing, &[session(0), flow(0, true, None, None), flow(3600, false, Some(7.0), None)]);
    assert_eq!(rows(&ing, "flow", Tier::M1), vec![(0, 7.0, 0.0)]);
}

#[test]
fn server_restart_attributes_the_gap_to_the_downtime_window() {
    let (_d, mut ing) = ingestor();
    feed(&mut ing, &[session(0), flow(0, true, Some(0.0), None), flow(3600, false, Some(60.0), None)]);
    // Restarted from a save made at shutdown: time moves on and the new session starts with full snapshots.
    feed(&mut ing, &[session(7200), flow(7200, true, Some(100.0), None)]);
    assert_eq!(rows(&ing, "flow", Tier::M1), vec![(0, 60.0, 0.0), (1, 40.0, 0.0)]);
    assert_eq!(ing.state(W).unwrap().epoch, 0);
}

#[test]
fn daemon_restart_resumes_from_stored_counters() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    {
        let mut ing = Ingestor::new(crate::db::open_and_migrate(&path).unwrap(), Retention::default());
        feed(&mut ing, &[session(0), flow(0, true, Some(10.0), None)]);
    }
    let mut ing = Ingestor::new(crate::db::open_and_migrate(&path).unwrap(), Retention::default());
    feed(&mut ing, &[flow(3600, false, Some(25.0), None)]);
    assert_eq!(rows(&ing, "flow", Tier::M1), vec![(0, 15.0, 0.0)]);
}

#[test]
fn rollback_discards_the_abandoned_future_and_rebaselines() {
    let (_d, mut ing) = ingestor();
    feed(
        &mut ing,
        &[
            session(0),
            flow(0, true, Some(0.0), None),
            flow(3600, false, Some(60.0), None),
            flow(7200, false, Some(120.0), None),
            flow(10800, false, Some(180.0), None),
            r#"{"type":"research_finished","name":"automation","level":1,"tick":9000}"#.to_owned(),
        ],
    );
    assert_eq!(rows(&ing, "flow", Tier::M1).len(), 3);
    // The server crashed and came back from an autosave at tick 3600.
    feed(&mut ing, &[session(3600), flow(3600, true, Some(60.0), None)]);
    let state = ing.state(W).unwrap();
    assert_eq!(state.epoch, 1);
    assert_eq!(state.last_tick, 3600);
    assert_eq!(rows(&ing, "flow", Tier::M1), vec![(0, 60.0, 0.0)]);
    assert_eq!(rows(&ing, "flow", Tier::M10), vec![(0, 60.0, 0.0)], "coarse buckets rebuilt from minutes");
    let events: i64 = ing.connection().query_row("SELECT count(*) FROM events", [], |r| r.get(0)).unwrap();
    assert_eq!(events, 0, "events after the rollback point are gone");
    // The new timeline continues from the snapshot, not from the abandoned counter value of 180.
    feed(&mut ing, &[flow(7200, false, Some(70.0), None)]);
    assert_eq!(rows(&ing, "flow", Tier::M1), vec![(0, 60.0, 0.0), (1, 10.0, 0.0)]);
    assert_eq!(rows(&ing, "flow", Tier::H1), vec![(0, 70.0, 0.0)]);
}

fn backfill(tick: u64, precision: &str, span: u64, input: &[f64]) -> String {
    let input: Vec<String> = input.iter().map(|v| v.to_string()).collect();
    format!(
        r#"{{"type":"backfill","tick":{tick},"id":1,"surface":"nauvis","kind":"item","precision":"{precision}","span":{span},"name":"iron-plate","quality":"normal","input":[{}],"output":{{}}}}"#,
        input.join(",")
    )
}

const BACKFILL_START: &str = r#"{"type":"backfill_start","id":1,"steps":5,"tick":7200}"#;

#[test]
fn backfill_fills_history_before_live_data() {
    let (_d, mut ing) = ingestor();
    feed(
        &mut ing,
        &[
            session(7200),
            BACKFILL_START.to_owned(),
            // Read at 7200, the newest closed sample is [5760, 6480), then [5040, 5760); both in minute 1.
            backfill(7200, "one_hour", 720, &[10.0, 20.0]),
        ],
    );
    assert_eq!(rows(&ing, "backfill", Tier::M1), vec![(1, 30.0, 0.0)]);
    assert_eq!(rows(&ing, "backfill", Tier::H1), vec![(0, 30.0, 0.0)]);
    assert!(rows(&ing, "flow", Tier::M1).is_empty(), "backfill never mixes into live data");
}

#[test]
fn backfill_skips_time_covered_by_live_data_or_a_finer_precision() {
    let (_d, mut ing) = ingestor();
    feed(
        &mut ing,
        &[
            session(7000),
            BACKFILL_START.to_owned(),
            // Read at 10000, so samples end at 9360: [8640, 9360), [7920, 8640) and [7200, 7920) are after
            // live start; [6480, 7200) straddles it and only its 520 ticks before 7000 count.
            backfill(10000, "one_hour", 720, &[1.0, 1.0, 1.0, 72.0]),
            // ten_hours samples within the last hour are covered by one_hour, so all of this is dropped.
            backfill(10000, "ten_hours", 7200, &[500.0]),
        ],
    );
    assert_eq!(rows(&ing, "backfill", Tier::M1), vec![(1, 52.0, 0.0)]);
    assert!(rows(&ing, "backfill", Tier::M10).iter().all(|r| r.1 == 52.0));
}

#[test]
fn coarse_backfill_only_reaches_the_finer_ones_horizon() {
    let (_d, mut ing) = ingestor();
    let now = 3 * crate::tiers::TICKS_PER_HOUR;
    feed(&mut ing, &[session(now), BACKFILL_START.to_owned()]);
    // ten_hours sample 60 (2 minutes each) covers [now - 2h, now - 2h + 2min): older than one_hour's horizon.
    let mut samples = vec![0.0; 60];
    samples[59] = 50.0;
    feed(&mut ing, &[backfill(now, "ten_hours", 7200, &samples)]);
    assert!(rows(&ing, "backfill", Tier::M1).is_empty(), "2-minute samples are too coarse for minute buckets");
    assert_eq!(total(&rows(&ing, "backfill", Tier::M10)), (50.0, 0.0));
    // A sample within the last hour (index 1) is dropped in favour of one_hour data.
    feed(&mut ing, &[backfill(now, "ten_hours", 7200, &[99.0])]);
    assert_eq!(total(&rows(&ing, "backfill", Tier::M10)), (50.0, 0.0));
}

#[test]
fn a_new_backfill_run_replaces_the_previous_one() {
    let (_d, mut ing) = ingestor();
    feed(&mut ing, &[session(7200), BACKFILL_START.to_owned(), backfill(7200, "one_hour", 720, &[10.0])]);
    feed(&mut ing, &[BACKFILL_START.to_owned(), backfill(7200, "one_hour", 720, &[10.0])]);
    assert_eq!(rows(&ing, "backfill", Tier::M1), vec![(1, 10.0, 0.0)]);
    let state = ing.state(W).unwrap();
    assert_eq!(state.backfill.as_ref().unwrap().records, 1);
}

#[test]
fn prune_drops_old_fine_buckets_only() {
    let hour = crate::tiers::TICKS_PER_HOUR;
    let (_d, mut ing) = ingestor_with(Retention { minute_ticks: hour, ten_minute_ticks: 2 * hour });
    feed(&mut ing, &[session(0), flow(0, true, Some(0.0), None)]);
    for h in 1..=4 {
        feed(&mut ing, &[flow(h * hour, false, Some(h as f64 * 600.0), None)]);
    }
    ing.prune().unwrap();
    let m1 = rows(&ing, "flow", Tier::M1);
    assert!(m1.iter().all(|r| r.0 >= 3 * 60), "minute buckets older than an hour pruned: {m1:?}");
    assert!(rows(&ing, "flow", Tier::M10).iter().all(|r| r.0 >= 2 * 6));
    assert_eq!(total(&rows(&ing, "flow", Tier::H1)), (2400.0, 0.0), "hours kept forever");
}

#[test]
fn evolution_and_events_are_recorded() {
    let (_d, mut ing) = ingestor();
    feed(
        &mut ing,
        &[
            session(0),
            r#"{"type":"evolution","tick":60,"surfaces":{"nauvis":{"factor":0.5,"time":0.1,"pollution":0.3,"spawners":0.1}}}"#.to_owned(),
            r#"{"type":"player","event":"joined","name":"cam","tick":61}"#.to_owned(),
            r#"{"type":"rocket_launched","surface":"nauvis","tick":62}"#.to_owned(),
        ],
    );
    let evo: f64 = ing.connection().query_row("SELECT factor FROM evolution", [], |r| r.get(0)).unwrap();
    assert_eq!(evo, 0.5);
    let kinds: Vec<String> = ing
        .connection()
        .prepare("SELECT kind FROM events ORDER BY tick")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(kinds, ["player", "rocket_launched"]);
    assert_eq!(ing.state(W).unwrap().players_online, 1);
}

#[test]
fn file_offsets_commit_with_the_batch() {
    let (_d, mut ing) = ingestor();
    let records = vec![parse(&session(0)).unwrap()];
    ing.apply(W, &records, Some(Source { position: Some(("w/a.jsonl", 123)), live: true })).unwrap();
    assert_eq!(ing.offset("w/a.jsonl").unwrap(), 123);
    assert!(ing.state(W).unwrap().last_seen.is_some(), "live data marks the world as seen");
}

#[test]
fn a_repeated_batch_is_skipped_even_when_split_over_reads() {
    let (dir, mut ing) = ingestor();
    let packet = |seq: u64| {
        format!(r#"{{"type":"packet","tick":0,"world":"w","stream":"a","seq":{seq},"from":1,"part":1,"parts":1}}"#)
    };
    feed(&mut ing, &[packet(1), session(0), flow(0, true, None, None), flow(3600, false, Some(10.0), None)]);
    feed(&mut ing, &[packet(2), flow(7200, false, Some(20.0), None)]);
    let before = rows(&ing, "flow", Tier::M1);
    // Batch 1 again, read in two halves with a daemon restart in between, then records in no batch.
    feed(&mut ing, &[packet(1), session(0)]);
    drop(ing);
    let conn = crate::db::open_and_migrate(&dir.path().join("t.db")).unwrap();
    let mut ing = Ingestor::new(conn, Retention::default());
    feed(&mut ing, &[flow(0, true, None, None), flow(3600, false, Some(10.0), None)]);
    assert_eq!(rows(&ing, "flow", Tier::M1), before);
    assert_eq!(ing.cursor(W).unwrap(), Some(Cursor { stream: "a".into(), seq: 2 }));
    let end = r#"{"type":"packets_end","tick":7200}"#.to_owned();
    feed(&mut ing, &[end, flow(10800, false, Some(25.0), None)]);
    assert_eq!(total(&rows(&ing, "flow", Tier::M1)), (25.0, 0.0));
}
