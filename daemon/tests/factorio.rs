//! Tests against the real game. Set `FACTORIO_BIN` to a Factorio 2.1 executable (the standalone zip works,
//! e.g. `Factorio_2.1.24/bin/x64/factorio.exe`); without it these tests print a notice and pass.
//!
//! Each test builds an isolated write-data directory, so the user's own Factorio data is never touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use factorio_stats::ingest::{Ingestor, Retention};
use factorio_stats::query::{self, Selection};
use factorio_stats::tail::Tailer;
use factorio_stats::tiers::Tier;
use factorio_stats::transport::Transport;
use factorio_stats::udp::UdpLink;
use serde_json::Value;

fn factorio() -> Option<PathBuf> {
    match std::env::var_os("FACTORIO_BIN") {
        Some(p) => Some(PathBuf::from(p)),
        None => {
            eprintln!("FACTORIO_BIN not set; skipping test against the real game");
            None
        }
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Forward slashes: Factorio's config.ini and command line accept them on every platform.
fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    bin: PathBuf,
}

impl Sandbox {
    /// The exporter and the test-scenario mod, without Space Age.
    fn new(bin: PathBuf) -> Self {
        Sandbox::with(bin, "factorio-stats-tests", false)
    }

    /// The exporter plus one of the mods under tests/factorio.
    fn with(bin: PathBuf, test_mod: &str, space_age: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let mods = root.join("mods");
        copy_dir(&repo().join("mod"), &mods.join("factorio-stats"));
        copy_dir(&repo().join("tests/factorio").join(test_mod), &mods.join(test_mod));
        let enabled = |name: &str, on: bool| format!(r#"{{"name":"{name}","enabled":{on}}}"#);
        let list = [
            enabled("base", true),
            enabled("factorio-stats", true),
            enabled(test_mod, true),
            enabled("quality", true),
            enabled("recycler", true),
            enabled("space-age", space_age),
            enabled("elevated-rails", space_age),
        ];
        fs::write(mods.join("mod-list.json"), format!(r#"{{"mods":[{}]}}"#, list.join(","))).unwrap();
        fs::write(
            root.join("config.ini"),
            format!("[path]\nread-data=__PATH__executable__/../../data\nwrite-data={}/data\n", slash(&root)),
        )
        .unwrap();
        Sandbox { _dir: dir, root, bin }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.bin);
        command
            .arg("--config")
            .arg(slash(&self.root.join("config.ini")))
            .arg("--mod-directory")
            .arg(slash(&self.root.join("mods")));
        command
    }

    /// Run the game headless with this sandbox's config and mods; returns its stdout. Panics with the log if
    /// it fails.
    fn run(&self, args: &[&str]) -> String {
        let out = self.command().args(args).output().expect("running Factorio");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "factorio {args:?} failed ({}):\n{stdout}", out.status);
        stdout
    }

    /// Run a scenario from the test mod; returns its stdout.
    fn run_scenario(&self, name: &str) -> String {
        self.run(&["--test-scenario", &format!("factorio-stats-tests/{name}"), "--test-ticks", "60000"])
    }

    fn script_output(&self) -> PathBuf {
        self.root.join("data/script-output")
    }
}

#[test]
fn lua_unit_tests() {
    let Some(bin) = factorio() else { return };
    let sandbox = Sandbox::new(bin);
    let stdout = sandbox.run_scenario("unit");
    let results: Vec<&str> = stdout.lines().filter_map(|l| l.split_once("TEST ").map(|(_, r)| r)).collect();
    for r in &results {
        println!("{r}");
    }
    assert!(results.iter().any(|r| r.starts_with("SUMMARY")), "no test summary in output:\n{stdout}");
    assert!(!results.iter().any(|r| r.starts_with("FAIL")), "Lua tests failed");
}

fn counter(conn: &rusqlite::Connection, world: &str, kind: &str, quality: &str, name: &str) -> (f64, f64) {
    conn.query_row(
        "SELECT c.input, c.output FROM counters c JOIN series s ON s.id = c.series
         WHERE s.world = ?1 AND s.kind = ?2 AND s.quality = ?3 AND s.name = ?4",
        [world, kind, quality, name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

fn sum(conn: &rusqlite::Connection, table: &str, world: &str, name: &str, quality: &str) -> (f64, f64) {
    conn.query_row(
        &format!(
            "SELECT coalesce(sum(f.input), 0), coalesce(sum(f.output), 0) FROM {table} f
             JOIN series s ON s.id = f.series
             WHERE s.world = ?1 AND s.name = ?2 AND s.quality = ?3 AND f.res = ?4"
        ),
        rusqlite::params![world, name, quality, Tier::H1.ticks() as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-6
}

/// Within one plate: backfill splits the sample straddling the seam proportionally, which can attribute a
/// fraction of a later production step to the tick or so before live data started.
fn near(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1.0
}

/// The whole pipeline: the mod in a real game, the files it writes, and the daemon's view of them.
#[test]
fn game_to_daemon() {
    let Some(bin) = factorio() else { return };
    let sandbox = Sandbox::new(bin);
    sandbox.run_scenario("e2e");

    let expected: Value = serde_json::from_str(
        &fs::read_to_string(sandbox.script_output().join("factorio-stats-e2e/expected.json")).unwrap(),
    )
    .unwrap();
    let world = expected["world"].as_str().unwrap();
    let resume_at = expected["resume_at"].as_u64().unwrap();

    let db = sandbox.root.join("stats.db");
    let mut ing = Ingestor::new(factorio_stats::db::open_and_migrate(&db).unwrap(), Retention::default());
    let tailer = Tailer { root: sandbox.script_output().join("factorio-stats"), delete_consumed: true };
    assert_eq!(tailer.poll(&mut ing).unwrap(), [world]);

    let state = ing.state(world).unwrap().clone();
    let conn = ing.connection();
    let live_start = state.live_start.unwrap();
    assert!((resume_at..=resume_at + 1).contains(&live_start), "live data starts when the exporter resumed");
    assert!(state.session.as_ref().unwrap().game_version.starts_with("2."));
    assert!(state.backfill.as_ref().is_some_and(|b| b.done && b.records > 0), "backfill ran: {:?}", state.backfill);
    assert!(state.research.is_some());
    assert!(state.evolution.contains_key("nauvis"));
    assert!(state.surfaces.iter().any(|s| s.name == "nauvis" && s.planet.as_deref() == Some("nauvis")));

    // The daemon's final counters are exactly the game's.
    let item = &expected["item"];
    let normal_in = item["input"]["normal"]["iron-plate"].as_f64().unwrap();
    let normal_out = item["output"]["normal"]["iron-plate"].as_f64().unwrap();
    let uncommon_in = item["input"]["uncommon"]["iron-plate"].as_f64().unwrap();
    assert_eq!(counter(conn, world, "item", "normal", "iron-plate"), (normal_in, normal_out));
    assert_eq!(counter(conn, world, "item", "uncommon", "iron-plate").0, uncommon_in);
    let water = expected["fluid"]["input"]["normal"]["water"].as_f64().unwrap();
    assert_eq!(counter(conn, world, "fluid", "normal", "water").0, water);
    assert_eq!(counter(conn, world, "kill", "normal", "small-biter").0, 3.0);

    // The scenario produces 10 plates (and consumes 2) every 60 ticks from tick 30. Before the exporter
    // resumed, that is all history; after, all live.
    let before = (resume_at / 60) as f64;
    let (live_in, live_out) = sum(conn, "flow", world, "iron-plate", "normal");
    assert!(close(live_in, normal_in - 10.0 * before), "live input {live_in}");
    assert!(close(live_out, normal_out - 2.0 * before), "live output {live_out}");
    // Uncommon plates only exist after the exporter started: all live, none backfilled.
    assert!(close(sum(conn, "flow", world, "iron-plate", "uncommon").0, uncommon_in));
    assert_eq!(sum(conn, "backfill", world, "iron-plate", "uncommon"), (0.0, 0.0));

    // Backfill recovers the history before the exporter resumed.
    let (back_in, back_out) = sum(conn, "backfill", world, "iron-plate", "normal");
    assert!(near(back_in, 10.0 * before), "backfilled input {back_in}");
    assert!(near(back_out, 2.0 * before), "backfilled output {back_out}");

    // And the API's series view joins them into one all-time history.
    let points = query::series(
        conn,
        world,
        &Selection { kind: "item", name: "iron-plate", quality: Some("normal"), surface: None },
        Tier::M1,
        0,
        state.last_tick,
    )
    .unwrap();
    let total: f64 = points.iter().map(|p| p.1).sum();
    assert!(near(total, normal_in), "all-time series total {total}");
    // Production was a steady 10 plates per second until it stopped at 4.5 minutes: 600 per minute, from
    // backfill for the first two minutes and live after. Live deltas are spread over each collection
    // interval, so allow a little slack at the edges of each.
    let per_minute: Vec<f64> = points.iter().map(|p| p.1).collect();
    assert_eq!(points[0].0, 0);
    assert!(per_minute.len() >= 4, "{per_minute:?}");
    assert!(per_minute[..4].iter().all(|v| (v - 600.0).abs() < 600.0 * 0.05), "steady 600/min: {per_minute:?}");
}

/// Configure the benchmark mod: one in `sparse` of its counters changes every second.
/// With `udp`, the mod itself plays the daemon that listens on that port.
fn write_load(sandbox: &Sandbox, enabled: bool, interval: u32, sparse: u32, udp: Option<u16>) {
    let udp = udp.map_or("nil".to_owned(), |port| port.to_string());
    fs::write(
        sandbox.root.join("mods/factorio-stats-bench/config.lua"),
        format!("return {{ enabled = {enabled}, interval = {interval}, sparse = {sparse}, udp = {udp} }}\n"),
    )
    .unwrap();
}

fn free_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Counts the datagrams that reach a port until stopped.
struct Counter {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<usize>,
}

impl Counter {
    fn start() -> Counter {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let port = socket.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let (mut buf, mut count) = (vec![0; 1 << 16], 0);
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                count += usize::from(socket.recv(&mut buf).is_ok());
            }
            count
        });
        Counter { port, stop, thread }
    }

    fn finish(self) -> usize {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}

/// Per-tick timings from `--benchmark-verbose all`, in milliseconds: (whole update, script update).
fn benchmark_ticks(stdout: &str) -> Vec<(f64, f64)> {
    let mut lines = stdout.lines().skip_while(|l| !l.starts_with("tick,"));
    let header: Vec<&str> = lines.next().expect("benchmark output has a header").split(',').collect();
    let col = |name: &str| header.iter().position(|h| *h == name).unwrap_or_else(|| panic!("no {name} column"));
    let (whole, script) = (col("wholeUpdate"), col("scriptUpdate"));
    lines
        .take_while(|l| l.starts_with('t'))
        .map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            let ms = |i: usize| f[i].parse::<f64>().unwrap() / 1e6;
            (ms(whole), ms(script))
        })
        .collect()
}

fn mean_and_p99(mut v: Vec<f64>) -> (f64, f64) {
    v.sort_by(f64::total_cmp);
    (v.iter().sum::<f64>() / v.len() as f64, v[v.len() * 99 / 100])
}

/// What the exporter costs the game, measured with the game's own benchmark mode under synthetic loads
/// (tests/factorio/factorio-stats-bench): every item at every quality and every fluid on 25 surfaces, about
/// 38,500 counters, all changing every second ("extreme", far beyond a real base) or one in ten ("large").
/// Prints per-tick script time with the exporter off, at a one-minute interval, and at one second (writing
/// files, or sending to a daemon over UDP), before and during a backfill. A
/// measurement, not a check:
///
/// `FACTORIO_BIN=... cargo test --release --test factorio ups_cost -- --ignored --nocapture`
#[test]
#[ignore = "measurement; takes a few minutes"]
fn ups_cost() {
    let Some(bin) = factorio() else { return };
    // The backfill starts 721 ticks in; collection alone is measured before it, backfill plus collection after.
    let (collecting, backfilling) = (100..720, 1200..4800);
    println!("load, exporter | collecting: script ms (p99), whole ms | backfilling: script ms (p99), whole ms");
    let loads = [("extreme", 1), ("large", 10)];
    let exporters = [
        ("off", false, 3600, false),
        ("1 min", true, 3600, false),
        ("1 s", true, 60, false),
        ("1 s, UDP", true, 60, true),
    ];
    for ((load, sparse), (exporter, enabled, interval, udp)) in loads.iter().flat_map(|l| exporters.map(|e| (*l, e))) {
        let sandbox = Sandbox::with(bin.clone(), "factorio-stats-bench", true);
        // Benchmarks don't take in messages, so the benchmark mod passes them on; what the exporter sends is real.
        let counter = udp.then(Counter::start);
        write_load(&sandbox, enabled, interval, sparse, counter.as_ref().map(|c| c.port));
        let save = slash(&sandbox.root.join("bench.zip"));
        sandbox.run(&["--create", &save]);
        let stdout = sandbox.run(&[
            "--enable-lua-udp",
            &free_port().to_string(),
            "--benchmark",
            &save,
            "--benchmark-ticks",
            &backfilling.end.to_string(),
            "--benchmark-runs",
            "1",
            "--benchmark-verbose",
            "all",
        ]);
        if let Some(counter) = counter {
            let count = counter.finish();
            assert!(count > 100, "only {count} datagrams arrived");
            assert!(!sandbox.script_output().join("factorio-stats").exists(), "nothing went to files");
        }
        let ticks = benchmark_ticks(&stdout);
        assert_eq!(ticks.len(), backfilling.end, "one line per tick");
        let summary = |range: std::ops::Range<usize>| {
            let (script, p99) = mean_and_p99(ticks[range.clone()].iter().map(|t| t.1).collect());
            let (whole, _) = mean_and_p99(ticks[range].iter().map(|t| t.0).collect());
            format!("{script:6.2} ({p99:6.2}), {whole:6.2}")
        };
        let name = format!("{load}, {exporter}");
        println!("{name:14} | {:>36} | {:>37}", summary(collecting.clone()), summary(backfilling.clone()));
    }
}

/// A real dedicated server under the "large" benchmark load, stopped when dropped.
struct Server {
    child: std::process::Child,
    sandbox: Sandbox,
}

impl Server {
    fn start(bin: PathBuf, lua_udp: Option<u16>) -> Server {
        let sandbox = Sandbox::with(bin.clone(), "factorio-stats-bench", true);
        write_load(&sandbox, true, 60, 10, None);
        let save = slash(&sandbox.root.join("server.zip"));
        sandbox.run(&["--create", &save]);
        let mut settings: Value = serde_json::from_str(
            &fs::read_to_string(bin.parent().unwrap().join("../../data/server-settings.example.json")).unwrap(),
        )
        .unwrap();
        settings["auto_pause"] = false.into();
        settings["visibility"] = serde_json::json!({ "public": false, "lan": false });
        settings["require_user_verification"] = false.into();
        let settings_path = sandbox.root.join("server-settings.json");
        fs::write(&settings_path, settings.to_string()).unwrap();
        let mut command = sandbox.command();
        command.args(["--start-server", &save, "--server-settings", &slash(&settings_path)]);
        command.args(["--bind", "127.0.0.1", "--port", &free_port().to_string()]);
        if let Some(port) = lua_udp {
            command.args(["--enable-lua-udp", &port.to_string()]);
        }
        let child = command.stdout(std::process::Stdio::null()).spawn().expect("starting the server");
        Server { child, sandbox }
    }

    fn ingestor(&self) -> Ingestor {
        let db = self.sandbox.root.join("stats.db");
        Ingestor::new(factorio_stats::db::open_and_migrate(&db).unwrap(), Retention::default())
    }

    fn link(&self, port: u16) -> UdpLink {
        UdpLink::open(port, Tailer { root: self.files(), delete_consumed: true }).unwrap()
    }

    fn files(&self) -> PathBuf {
        self.sandbox.script_output().join("factorio-stats")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Poll until `done`, which gets every world that changed. Panics after a minute and a half.
fn poll_until(link: &mut UdpLink, ing: &mut Ingestor, what: &str, mut done: impl FnMut(&mut Ingestor, &str) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        for world in link.poll(ing, Duration::from_millis(200)).unwrap() {
            if done(ing, &world) {
                return;
            }
        }
    }
}

/// Every counter minus everything recorded for it. Constant unless amounts are lost or counted twice.
fn unaccounted(ing: &Ingestor) -> std::collections::BTreeMap<i64, (i64, i64)> {
    let mut stmt = ing
        .connection()
        .prepare(
            "SELECT c.series, c.input - coalesce(sum(f.input), 0), c.output - coalesce(sum(f.output), 0)
             FROM counters c LEFT JOIN flow f ON f.series = c.series AND f.res = ?1 GROUP BY c.series",
        )
        .unwrap();
    stmt.query_map([Tier::H1.ticks() as i64], |r| {
        Ok((r.get(0)?, (r.get::<_, f64>(1)?.round() as i64, r.get::<_, f64>(2)?.round() as i64)))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

/// A daemon receives a real server's records over UDP, dies, and is replaced: the game carries on in files
/// meanwhile, and nothing is lost or counted twice across either change.
#[test]
fn live_over_udp() {
    let Some(bin) = factorio() else { return };
    let port = free_port();
    let server = Server::start(bin, Some(port));

    let mut ing = server.ingestor();
    let mut link = server.link(port);
    let mut world = String::new();
    // Past the first cycle, which only sets baselines, and into the backfill.
    poll_until(&mut link, &mut ing, "records over UDP", |ing, w| {
        world = w.to_owned();
        ing.state(w).unwrap().last_tick >= 900
    });
    assert!(!server.files().exists(), "a daemon that was listening from the start gets everything over UDP");
    let first = ing.cursor(&world).unwrap().expect("a stream");
    let baseline = unaccounted(&ing);
    assert!(baseline.len() > 30_000, "{} counters", baseline.len());

    // The daemon dies; after a few seconds the mod gives up on it.
    drop((link, ing));
    let deadline = Instant::now() + Duration::from_secs(30);
    let session_file = |f: &fs::DirEntry| f.file_name().to_string_lossy().ends_with("-0001.jsonl");
    while !fs::read_dir(server.files().join(&world)).is_ok_and(|d| d.flatten().any(|f| session_file(&f))) {
        assert!(Instant::now() < deadline, "the game did not go back to files");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(3));

    let mut ing = server.ingestor();
    let mut link = server.link(port);
    let mut resumed = None;
    poll_until(&mut link, &mut ing, "a new stream after the restart", |ing, w| {
        let tick = ing.state(w).unwrap().last_tick;
        if resumed.is_none() && ing.cursor(w).unwrap().is_some_and(|c| c.stream != first.stream) {
            resumed = Some(tick);
        }
        resumed.is_some_and(|t| tick >= t + 180)
    });
    assert_eq!(link.warning(), None);
    let after = unaccounted(&ing);
    let wrong: Vec<_> = baseline.iter().filter(|(s, v)| after.get(s) != Some(v)).take(5).collect();
    assert!(wrong.is_empty(), "amounts lost or counted twice: {wrong:?}");
    assert!(ing.state(&world).unwrap().backfill.as_ref().is_some_and(|b| b.records > 0), "backfill came too");
}

/// Without the launch flag the game ignores UDP silently: records keep coming from files, with a warning.
#[test]
fn udp_without_the_launch_flag() {
    let Some(bin) = factorio() else { return };
    let server = Server::start(bin, None);
    let mut ing = server.ingestor();
    let mut link = server.link(free_port());
    let deadline = Instant::now() + Duration::from_secs(90);
    while link.warning().is_none() {
        assert!(Instant::now() < deadline, "no warning");
        link.poll(&mut ing, Duration::from_millis(500)).unwrap();
    }
    assert!(link.warning().unwrap().contains("--enable-lua-udp"));
}
