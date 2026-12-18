//! Tests against the real game. Set `FACTORIO_BIN` to a Factorio 2.1 executable (the standalone zip works,
//! e.g. `Factorio_2.1.24/bin/x64/factorio.exe`); without it these tests print a notice and pass.
//!
//! Each test builds an isolated write-data directory, so the user's own Factorio data is never touched.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use factorio_stats::control::link::{GameLink, LinkError, RconLink};
use factorio_stats::ingest::{Ingestor, Retention};
use factorio_stats::query::{self, SeriesQuery};
use factorio_stats::tail::Tailer;
use factorio_stats::tiers::Tier;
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
    fn new(bin: PathBuf) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let mods = root.join("mods");
        copy_dir(&repo().join("mod"), &mods.join("factorio-stats"));
        copy_dir(&repo().join("control-mod"), &mods.join("factorio-control"));
        copy_dir(&repo().join("chaos-mod"), &mods.join("factorio-control-chaos"));
        copy_dir(&repo().join("tests/factorio/factorio-stats-tests"), &mods.join("factorio-stats-tests"));
        let enabled = |name: &str, on: bool| format!(r#"{{"name":"{name}","enabled":{on}}}"#);
        let list = [
            enabled("base", true),
            enabled("factorio-stats", true),
            enabled("factorio-control", true),
            enabled("factorio-control-chaos", true),
            enabled("factorio-stats-tests", true),
            enabled("quality", true),
            enabled("recycler", true),
            enabled("space-age", false),
            enabled("elevated-rails", false),
        ];
        fs::write(mods.join("mod-list.json"), format!(r#"{{"mods":[{}]}}"#, list.join(","))).unwrap();
        fs::write(
            root.join("config.ini"),
            format!("[path]\nread-data=__PATH__executable__/../../data\nwrite-data={}/data\n", slash(&root)),
        )
        .unwrap();
        Sandbox { _dir: dir, root, bin }
    }

    /// Run a scenario from the test mod; returns its stdout. Panics with the log if it fails.
    fn run_scenario(&self, name: &str) -> String {
        let out = Command::new(&self.bin)
            .arg("--config")
            .arg(slash(&self.root.join("config.ini")))
            .arg("--mod-directory")
            .arg(slash(&self.root.join("mods")))
            .args(["--test-scenario", &format!("factorio-stats-tests/{name}"), "--test-ticks", "60000"])
            .output()
            .expect("running Factorio");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "scenario {name} failed ({}):\n{stdout}", out.status);
        stdout
    }

    fn script_output(&self) -> PathBuf {
        self.root.join("data/script-output")
    }

    /// Run a scenario from the test mod on a real headless server with RCON on a free local port.
    fn start_server(&self, scenario: &str) -> Server {
        let rcon_port = free_port();
        let game_port = free_port();
        let settings = self.root.join("server-settings.json");
        fs::write(&settings, server_settings(&self.bin).to_string()).unwrap();
        let mut command = Command::new(&self.bin);
        command
            .arg("--config")
            .arg(slash(&self.root.join("config.ini")))
            .arg("--mod-directory")
            .arg(slash(&self.root.join("mods")))
            .args(["--start-server-load-scenario", &format!("factorio-stats-tests/{scenario}")])
            .arg("--server-settings")
            .arg(slash(&settings))
            .args(["--port", &game_port.to_string()])
            .args(["--rcon-bind", &format!("127.0.0.1:{rcon_port}"), "--rcon-password", Server::PASSWORD])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().expect("starting the Factorio server");
        let log = Arc::new(Mutex::new(Vec::new()));
        let stdout = child.stdout.take().unwrap();
        let sink = log.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                sink.lock().unwrap().push(line);
            }
        });
        let mut server = Server { child, rcon: format!("127.0.0.1:{rcon_port}"), game_port, log };
        server.wait_for("Starting RCON interface", Duration::from_secs(120));
        server
    }
}

/// A free local port, for both the game's UDP port and RCON's TCP port. Racy, but fine for tests.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// The example settings shipped with the game (every key must be present), private and without autosaves.
fn server_settings(bin: &Path) -> Value {
    let example = bin.parent().unwrap().join("../../data/server-settings.example.json");
    let mut settings: serde_json::Map<String, Value> =
        serde_json::from_str(&fs::read_to_string(&example).unwrap()).unwrap();
    settings.retain(|k, _| !k.starts_with('_'));
    settings.insert("name".into(), "factorio-stats tests".into());
    settings.insert("visibility".into(), serde_json::json!({ "public": false, "lan": false }));
    settings.insert("require_user_verification".into(), false.into());
    settings.insert("autosave_interval".into(), 0.into());
    settings.insert("auto_pause".into(), false.into());
    Value::Object(settings)
}

/// A running headless server. Killed (by its process handle) on drop.
struct Server {
    child: Child,
    rcon: String,
    game_port: u16,
    log: Arc<Mutex<Vec<String>>>,
}

impl Server {
    const PASSWORD: &str = "factorio-stats-tests";

    fn link(&self) -> RconLink {
        RconLink::new(&self.rcon, Self::PASSWORD, Duration::from_secs(10))
    }

    fn log(&self) -> String {
        self.log.lock().unwrap().join("\n")
    }

    fn wait_for(&mut self, needle: &str, timeout: Duration) {
        let start = Instant::now();
        while !self.log.lock().unwrap().iter().any(|l| l.contains(needle)) {
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!("server exited ({status}) before {needle:?}:\n{}", self.log());
            }
            assert!(start.elapsed() < timeout, "no {needle:?} within {timeout:?}:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

#[test]
fn lua_unit_tests() {
    run_lua_tests("unit");
}

#[test]
fn control_lua_unit_tests() {
    run_lua_tests("control-unit");
}

#[test]
fn web_combinator_tests() {
    run_lua_tests("combinator");
}

#[test]
fn chaos_example_tests() {
    run_lua_tests("chaos");
}

/// Run a scenario that uses `lib/harness.lua` and fail on any failed Lua test.
fn run_lua_tests(scenario: &str) {
    let Some(bin) = factorio() else { return };
    let sandbox = Sandbox::new(bin);
    let stdout = sandbox.run_scenario(scenario);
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
        &SeriesQuery {
            kind: "item",
            name: "iron-plate",
            quality: Some("normal"),
            surface: None,
            tier: Tier::M1,
            from: 0,
            to: state.last_tick,
        },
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

/// The RCON link against a real server: replies, auth failure, and a server that goes away.
#[tokio::test]
async fn rcon_link_to_a_real_server() {
    let Some(bin) = factorio() else { return };
    let sandbox = Sandbox::new(bin);
    let mut server = sandbox.start_server("server");
    let link = server.link();

    let reply = link.send("/test-echo hello").await.unwrap();
    assert!(reply.starts_with("tick=") && reply.trim_end().ends_with(" hello"), "{reply:?}");
    let reply = link.send(&format!("/test-echo {}", "x".repeat(100_000))).await.unwrap();
    assert_eq!(reply.trim_end().len(), reply.find(' ').unwrap() + 1 + 100_000, "large command round trip");

    let wrong = RconLink::new(&server.rcon, "wrong", Duration::from_secs(10));
    assert!(matches!(wrong.send("/test-echo x").await, Err(LinkError::Config(_))));

    server.stop();
    assert!(matches!(link.send("/test-echo gone").await, Err(LinkError::Unavailable(_))));
}

/// Every record the control mod has written so far, in file order.
fn control_records(script_output: &Path) -> Vec<Value> {
    let mut records = Vec::new();
    let Ok(worlds) = fs::read_dir(script_output.join("factorio-control")) else { return records };
    for world in worlds {
        let mut files: Vec<PathBuf> = fs::read_dir(world.unwrap().path()).unwrap().map(|f| f.unwrap().path()).collect();
        files.sort();
        for file in files {
            let text = fs::read_to_string(file).unwrap();
            records.extend(text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()));
        }
    }
    records
}

/// Request batches over RCON to the control mod on a real server: synchronous acks, deduplication, and the
/// durable records in the output files.
#[tokio::test]
async fn control_over_rcon() {
    let Some(bin) = factorio() else { return };
    let sandbox = Sandbox::new(bin);
    let server = sandbox.start_server("server");
    let link = server.link();

    let batch = serde_json::json!({ "v": 1, "batch": [
        { "id": "t1", "action": "fctl.ping", "actor": { "principal": "test", "role": "observe" } },
        { "id": "t2", "action": "fctl.chat", "args": { "text": "The Factory Must Grow!" },
          "actor": { "principal": "test", "role": "interact" } },
        { "id": "t3", "action": "fctl.chat", "args": {}, "actor": { "principal": "test", "role": "interact" } },
    ]});
    let command = format!("/fctl {batch}");
    let reply: Value = serde_json::from_str(&link.send(&command).await.unwrap()).unwrap();
    let acks = reply["acks"].as_array().unwrap();
    assert_eq!(acks[0]["status"], "done", "{reply}");
    assert!(acks[0]["result"]["tick"].is_u64(), "{reply}");
    assert_eq!(acks[1]["status"], "done", "{reply}");
    assert_eq!(acks[2]["status"], "rejected", "{reply}");
    assert_eq!(acks[2]["code"], "invalid_args", "{reply}");

    let again: Value = serde_json::from_str(&link.send(&command).await.unwrap()).unwrap();
    assert!(again["acks"].as_array().unwrap().iter().all(|a| a["status"] == "duplicate"), "{again}");

    // The same outcomes, durably, plus what the daemon needs to know about the game.
    let start = Instant::now();
    loop {
        let records = control_records(&sandbox.script_output());
        let has = |t: &str| records.iter().any(|r| r["type"] == t);
        let result = |id: &str| records.iter().find(|r| r["type"] == "result" && r["id"] == id).cloned();
        if has("heartbeat") && result("t3").is_some() {
            assert_eq!(records[0]["type"], "segment");
            assert!(has("session") && has("registry") && has("links") && has("lockdown"));
            let registry = records.iter().find(|r| r["type"] == "registry").unwrap();
            assert_eq!(registry["actions"]["fctl.chat"]["role"], "interact");
            assert_eq!(result("t1").unwrap()["ok"], true);
            assert_eq!(result("t2").unwrap()["principal"], "test");
            assert_eq!(result("t3").unwrap()["error"]["code"], "invalid_args");
            assert_eq!(records.iter().filter(|r| r["type"] == "result").count(), 3, "duplicates write nothing");
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "missing records: {records:#?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The whole control path on a real server: HTTP → daemon (auth, audit) → RCON → mod → output files →
/// daemon (view, audit, results).
#[tokio::test]
async fn daemon_control_end_to_end() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use factorio_stats::control::{self, auth::Role, ingest::ControlSink, service::Settings, view::Shared};
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tower::ServiceExt;

    let Some(bin) = factorio() else { return };
    let sandbox = Sandbox::new(bin);
    let server = sandbox.start_server("server");

    let db_path = sandbox.root.join("control.db");
    let conn = control::db::open_and_migrate(&db_path).unwrap();
    let web = control::auth::create(&conn, "web", Role::Interact, None).unwrap();
    let ops = control::auth::create(&conn, "ops", Role::Admin, None).unwrap();
    let shared = Arc::new(Shared::new(control::ingest::load_view(&conn).unwrap()));
    let mut sink = ControlSink::new(conn, shared.clone());
    let tailer = Tailer { root: sandbox.script_output().join("factorio-control"), delete_consumed: true };
    let stop = Arc::new(AtomicBool::new(false));
    let ingest = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                tailer.poll(&mut sink).unwrap();
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    };
    let control = Arc::new(control::service::Control::new(
        server.link(),
        shared.clone(),
        control::db::open(&db_path).unwrap(),
        Settings { paused_hold: Duration::from_secs(10) },
    ));
    let app = control::api::router(control.clone());
    let call = async |token: &str, method: &str, uri: &str, body: Option<Value>| {
        let req = Request::builder().method(method).uri(uri).header(header::AUTHORIZATION, format!("Bearer {token}"));
        let req = match body {
            Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        };
        let res = app.clone().oneshot(req.unwrap()).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice::<Value>(&bytes).unwrap())
    };
    let wait = async |what: &str, check: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !check() {
            assert!(start.elapsed() < Duration::from_secs(20), "no {what}:\n{}", server.log());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };

    wait("running game with a registry", &|| {
        shared.read(|v| v.running(control::auth::now_ms()) && v.actions.contains_key("fctl.chat"))
    })
    .await;
    let (status, body) = call(&web, "GET", "/api/control/status", None).await;
    assert_eq!((status, &body["running"]), (StatusCode::OK, &Value::Bool(true)), "{body}");

    let (status, ack) = call(
        &web,
        "POST",
        "/api/control/actions/fctl.chat",
        Some(serde_json::json!({ "args": { "text": "The Factory Must Grow!" } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ack}");
    assert_eq!(ack["status"], "done");
    let id = ack["id"].as_str().unwrap().to_owned();
    let uri = format!("/api/control/requests/{id}");
    let mut trail = Value::Null;
    let start = Instant::now();
    while trail["result"].is_null() {
        assert!(start.elapsed() < Duration::from_secs(10), "no result record for {id}: {trail}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        trail = call(&web, "GET", &uri, None).await.1;
    }
    assert_eq!(trail["result"]["ok"], true, "{trail}");
    let kinds: Vec<&str> = trail["trail"].as_array().unwrap().iter().map(|r| r["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["submitted", "ack", "result"]);

    // The mod's own checks: no such player (admins skip the daemon's link check).
    let (status, ack) = call(
        &ops,
        "POST",
        "/api/control/actions/fctl.say",
        Some(serde_json::json!({ "args": { "text": "hi" }, "as_player": "nobody" })),
    )
    .await;
    assert_eq!((status, &ack["code"]), (StatusCode::UNPROCESSABLE_ENTITY, &Value::from("invalid_args")), "{ack}");

    // The scenario feeds 5 iron plates into the "desync" channel; set its outputs from the web.
    wait("channel inputs", &|| {
        shared.read(|v| v.channels.get("desync").is_some_and(|c| c.inputs.contains_key("item/iron-plate/normal")))
    })
    .await;
    let (_, channel) = call(&web, "GET", "/api/control/channels/desync", None).await;
    assert_eq!(channel["inputs"][0]["count"], 5, "{channel}");
    let outputs = serde_json::json!([{ "signal": { "type": "virtual", "name": "signal-A" }, "count": 42 }]);
    let (status, ack) =
        call(&web, "PUT", "/api/control/channels/desync/outputs", Some(serde_json::json!({ "signals": outputs })))
            .await;
    assert_eq!(status, StatusCode::OK, "{ack}");
    wait("outputs record", &|| shared.read(|v| v.channels["desync"].outputs.len() == 1)).await;
    assert_eq!(shared.read(|v| v.channels["desync"].outputs[0]["count"].clone()), 42);

    // Saved with the offsets, for a daemon restart.
    let saved = control::ingest::load_view(&control::db::open(&db_path).unwrap()).unwrap();
    assert_eq!(saved.channels["desync"].outputs, shared.read(|v| v.channels["desync"].outputs.clone()));

    stop.store(true, Ordering::Relaxed);
    ingest.join().unwrap();
}

/// A child process killed (by its handle) on drop.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(windows)]
fn no_window(command: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
fn no_window(command: &mut Command) -> &mut Command {
    command
}

/// The dashboard in a headless browser (Playwright, `web/e2e`) against the real daemon binary and a headless server.
/// Needs a dashboard build (`bun run --cwd web build`), Node, and Playwright's Chromium
/// (`bun run --cwd web e2e:install`).
#[test]
fn web_dashboard_in_a_browser() {
    use factorio_stats::control::{self, auth::Role};

    let Some(bin) = factorio() else { return };
    let web = repo().join("web");
    let dist = web.join("dist");
    assert!(
        dist.join("index.html").is_file(),
        "no dashboard build in {}: run `bun run --cwd web build` first",
        dist.display()
    );
    let sandbox = Sandbox::new(bin);
    let server = sandbox.start_server("server");

    let control_db = sandbox.root.join("control.db");
    let conn = control::db::open_and_migrate(&control_db).unwrap();
    let ops = control::auth::create(&conn, "ops", Role::Admin, None).unwrap();
    let viewer = control::auth::create(&conn, "web", Role::Interact, None).unwrap();
    drop(conn);
    let password = sandbox.root.join("rcon-password.txt");
    fs::write(&password, Server::PASSWORD).unwrap();

    let addr = format!("127.0.0.1:{}", free_port());
    let daemon_log = sandbox.root.join("daemon.log");
    let log_file = fs::File::create(&daemon_log).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_factorio-stats"));
    command
        .arg("--script-output")
        .arg(sandbox.script_output())
        .arg("--db")
        .arg(sandbox.root.join("stats.db"))
        .arg("--control-db")
        .arg(&control_db)
        .args(["--listen", &addr])
        .arg("--web-dir")
        .arg(&dist)
        .args(["--rcon-addr", &server.rcon])
        .arg("--rcon-password-file")
        .arg(&password)
        .stdin(Stdio::null())
        .stdout(log_file.try_clone().unwrap())
        .stderr(log_file);
    let _daemon = KillOnDrop(no_window(&mut command).spawn().expect("starting the daemon"));
    let start = Instant::now();
    while std::net::TcpStream::connect(&addr).is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "daemon not listening on {addr}:\n{}",
            fs::read_to_string(&daemon_log).unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    let mut command = Command::new("bun");
    command
        .args(["run", "e2e"])
        .current_dir(&web)
        .env("FACTORIO_E2E_BASE", format!("http://{addr}"))
        .env("FACTORIO_E2E_OPS_TOKEN", &ops)
        .env("FACTORIO_E2E_WEB_TOKEN", &viewer)
        .stdin(Stdio::null());
    let status = no_window(&mut command).status().expect("running `bun run e2e` (is Bun on PATH?)");
    assert!(
        status.success(),
        "browser tests failed ({status}); traces are in web/test-results\ndaemon log:\n{}\nserver log:\n{}",
        fs::read_to_string(&daemon_log).unwrap(),
        server.log()
    );
}

/// Multiplayer determinism: a server and one real client (on a hidden desktop, so nothing shows on screen) run the
/// same control workload; then a hash of the control mod's storage is written into the map and a CRC check forced.
#[cfg(windows)]
mod desync {
    use super::*;
    use hidden_desktop::HiddenDesktop;
    use serde_json::json;

    fn actor(role: &str) -> Value {
        json!({ "principal": "tester", "role": role })
    }

    struct Requests {
        next: u32,
        batch: Vec<Value>,
    }

    impl Requests {
        fn add(&mut self, action: &str, args: Value, actor: Value) -> &mut Self {
            self.next += 1;
            self.batch.push(json!({ "id": format!("d{}", self.next), "action": action, "args": args, "actor": actor }));
            self
        }

        /// Send the batch (and then the same batch again, which must all be duplicates).
        async fn send(&mut self, link: &RconLink) {
            let command = format!("/fctl {}", json!({ "v": 1, "batch": self.batch }));
            let reply = link.send(&command).await.unwrap();
            assert!(reply.contains("\"acks\""), "{reply}");
            let again = link.send(&command).await.unwrap();
            assert!(!again.contains("\"done\""), "resent requests ran again: {again}");
            self.batch.clear();
        }
    }

    /// Requests covering every code path that keeps state: results, rejections, queueing, rate limits, lockdown,
    /// link offers, custom events and an external mod's action.
    async fn workload(link: &RconLink, r: &mut Requests, joined: bool) {
        r.add("fctl.ping", json!({}), actor("observe"))
            .add("fctl.chat", json!({ "text": "hello [font=x]world" }), actor("interact"))
            .add("fctl.raise", json!({ "topic": "t", "data": { "n": 1 } }), actor("interact"))
            .add("fctl.link_offer", json!({ "player": "client1", "code": "LINK01" }), actor("interact"))
            .add(
                "fctl.say",
                json!({ "text": "hi" }),
                json!({ "principal": "tester", "role": "player", "player": "client1" }),
            )
            .add(
                "fctl-test.place",
                json!({ "position": { "x": if joined { 7 } else { 5 }, "y": 5 } }),
                actor("interact"),
            )
            .add("fctl.chat", json!({}), actor("interact"))
            .add(
                "fctl.signals.set",
                json!({ "channel": "desync", "signals": [
                    { "signal": { "type": "virtual", "name": "signal-A" }, "count": if joined { 2 } else { 1 } },
                ] }),
                actor("interact"),
            )
            .add("fctl.signals.get", json!({ "channel": "desync" }), actor("observe"));
        for _ in 0..8 {
            r.add("fctl.chat", json!({ "text": "rate limited after five" }), actor("interact"));
        }
        for _ in 0..25 {
            r.add("fctl.ping", json!({}), actor("observe"));
        }
        r.send(link).await;
        link.send("/fctl lockdown on").await.unwrap();
        r.add("fctl.chat", json!({ "text": "locked" }), actor("interact"));
        r.send(link).await;
        link.send("/fctl lockdown off").await.unwrap();
    }

    /// Returns whether the client desynced, or None without FACTORIO_BIN.
    async fn run(diverge: bool) -> Option<bool> {
        let bin = factorio()?;
        let sandbox = Sandbox::new(bin.clone());
        let mut server = sandbox.start_server("server");
        let link = server.link();
        let mut requests = Requests { next: 0, batch: Vec::new() };

        workload(&link, &mut requests, false).await;
        if diverge {
            // A plain Lua local moves on the server before the client loads the map: the positive control.
            link.send("/test-desync").await.unwrap();
        }

        let client_box = Sandbox::new(bin.clone());
        fs::create_dir_all(client_box.root.join("data")).unwrap();
        fs::write(client_box.root.join("data/player-data.json"), r#"{"service-username":"client1"}"#).unwrap();
        let desktop = HiddenDesktop::new().unwrap();
        let args = [
            "--config".to_owned(),
            slash(&client_box.root.join("config.ini")),
            "--mod-directory".to_owned(),
            slash(&client_box.root.join("mods")),
            "--mp-connect".to_owned(),
            format!("127.0.0.1:{}", server.game_port),
            "--disable-audio".to_owned(),
            "--window-size".to_owned(),
            "640x480".to_owned(),
        ];
        let client = desktop.spawn(&bin, &args).unwrap();
        server.wait_for("[JOIN] client1 joined the game", Duration::from_secs(120));

        workload(&link, &mut requests, true).await;
        if diverge {
            link.send("/test-desync").await.unwrap();
        }
        // Let queued requests drain on both peers, then compare.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let fingerprint = link.send("/test-fingerprint").await.unwrap();
        assert!(fingerprint.contains("placed=true"), "{fingerprint}");
        link.send("/test-crc").await.unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;

        let client_log = fs::read_to_string(client_box.root.join("data/factorio-current.log")).unwrap_or_default();
        let server_log = server.log();
        assert!(client.try_wait().is_none() || client_log.contains("Desynced"), "client exited:\n{client_log}");
        let desynced = client_log.contains("Multiplayer desynchronisation") || server_log.contains("playerDesynced");
        drop(client);
        Some(desynced)
    }

    #[tokio::test]
    async fn control_requests_keep_peers_in_sync() {
        if let Some(desynced) = run(false).await {
            assert!(!desynced, "the client desynced");
        }
    }

    /// Proves the test above can fail: state that diverged before the join is caught.
    #[tokio::test]
    async fn desync_test_catches_a_desync() {
        if let Some(desynced) = run(true).await {
            assert!(desynced, "a deliberate desync went unnoticed");
        }
    }
}
