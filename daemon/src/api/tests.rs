use super::*;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use tower::ServiceExt;

use crate::ingest::Ingestor;
use crate::protocol::parse;

struct Fixture {
    _dir: tempfile::TempDir,
    app: Router,
    state: AppState,
    ing: Ingestor,
}

fn flow(minute: u64, amount: u64) -> String {
    format!(
        r#"{{"type":"flow","tick":{},"surface":"nauvis","kind":"item","full":false,"input":{{"normal":{{"iron-plate":{}}}}},"output":{{}}}}"#,
        minute * 3600,
        amount
    )
}

impl Fixture {
    /// Ingest records the way the daemon does, then publish the world as the ingest thread would.
    fn ingest(&mut self, lines: &[String]) {
        let records: Vec<_> = lines.iter().map(|l| parse(l).unwrap()).collect();
        self.ing.apply("w", &records, None).unwrap();
        self.state.hub().publish(self.ing.state("w").unwrap().clone());
    }
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let mut ing = Ingestor::new(crate::db::open_and_migrate(&path).unwrap(), Default::default());
    let mut lines = vec![
        r#"{"type":"session","world":"w","ticks_played":0,"game_version":"2.1.24","mod_version":"2.0.0","seed":1,"multiplayer":true,"interval":3600,"speed":1,"tick":0}"#.to_owned(),
        r#"{"type":"flow","tick":0,"surface":"nauvis","kind":"item","full":true,"input":{},"output":{}}"#.to_owned(),
        r#"{"type":"player","event":"joined","name":"cam","tick":10}"#.to_owned(),
    ];
    lines.extend((1..=20u64).map(|minute| flow(minute, minute * 60)));
    let records: Vec<_> = lines.iter().map(|l| parse(l).unwrap()).collect();
    ing.apply("w", &records, None).unwrap();
    let state = AppState::open(&path, 2, ing.fine()).unwrap();
    Fixture { _dir: dir, app: router(state.clone(), no_planets(), None), state, ing }
}

fn no_planets() -> Arc<Planets> {
    Arc::new(Planets::new(None))
}

async fn get(app: &Router, uri: &str) -> (StatusCode, HeaderMap, serde_json::Value) {
    get_with(app, Request::get(uri).body(Body::empty()).unwrap()).await
}

async fn get_with(app: &Router, req: Request<Body>) -> (StatusCode, HeaderMap, serde_json::Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json = if body.is_empty() { serde_json::Value::Null } else { serde_json::from_slice(&body).unwrap() };
    (status, headers, json)
}

#[tokio::test]
async fn lists_and_gets_worlds() {
    let f = fixture();
    let (status, _, body) = get(&f.app, "/api/worlds").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body[0]["id"], "w");
    assert_eq!(body[0]["status"], "unknown", "only backlog read so far");
    let (_, _, world) = get(&f.app, "/api/worlds/w").await;
    assert_eq!(world["players"]["cam"]["online"], true);
    assert_eq!(world["data_version"], "0.0");
    let (status, _, _) = get(&f.app, "/api/worlds/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn series_is_cacheable_only_when_settled_and_versioned() {
    let f = fixture();
    let (status, headers, body) = get(&f.app, "/api/worlds/w/series?kind=item&name=iron-plate&res=1m").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["points"].as_array().unwrap().len(), 20);
    assert_eq!(body["points"][0], serde_json::json!([0, 60.0, 0.0]));
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    let etag = headers[header::ETAG].clone();

    // Same request with the ETag: not modified.
    let req = Request::get("/api/worlds/w/series?kind=item&name=iron-plate&res=1m")
        .header(header::IF_NONE_MATCH, etag)
        .body(Body::empty())
        .unwrap();
    let (status, _, _) = get_with(&f.app, req).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);

    // A settled range with the current version is immutable.
    let (_, headers, _) = get(&f.app, "/api/worlds/w/series?kind=item&name=iron-plate&res=1m&to=36000&v=0.0").await;
    assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
    // The live edge never is, nor a stale version.
    let (_, headers, _) = get(&f.app, "/api/worlds/w/series?kind=item&name=iron-plate&res=1m&to=72000&v=0.0").await;
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    let (_, headers, _) = get(&f.app, "/api/worlds/w/series?kind=item&name=iron-plate&res=1m&to=36000&v=7.0").await;
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
}

#[tokio::test]
async fn series_rejects_bad_parameters() {
    let f = fixture();
    let (status, _, body) = get(&f.app, "/api/worlds/w/series?kind=item&name=x&res=5m").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("1s, 1m"));
    let (status, _, _) = get(&f.app, "/api/worlds/w/series?kind=item&name=x&from=10&to=5").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn last_ten_minutes_at_one_second() {
    let f = fixture();
    // One plate per second throughout; only the last ten minutes are kept at this resolution.
    let (status, headers, body) = get(&f.app, "/api/worlds/w/series?kind=item&name=iron-plate&res=1s").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    assert_eq!((body["res"].as_str(), body["res_ticks"].as_u64()), (Some("1s"), Some(60)));
    let points = body["points"].as_array().unwrap();
    assert_eq!(points.len(), 600);
    assert_eq!(points[0], serde_json::json!([36000, 1.0, 0.0]));
    assert_eq!(points[599][0], 71940);
    let (_, _, rates) = get(&f.app, "/api/worlds/w/rates?kind=item&window=1m").await;
    assert_eq!((rates[0]["name"].as_str(), rates[0]["input"].as_f64()), (Some("iron-plate"), Some(60.0)));
    let (_, _, rates) = get(&f.app, "/api/worlds/w/rates?kind=item&window=5s").await;
    assert_eq!(rates[0]["input"], 60.0);
}

#[tokio::test]
async fn rates_catalog_and_events() {
    let f = fixture();
    let (_, _, rates) = get(&f.app, "/api/worlds/w/rates?kind=item&window=10m").await;
    assert_eq!(rates[0]["name"], "iron-plate");
    assert_eq!(rates[0]["input"], 60.0);
    let (status, _, _) = get(&f.app, "/api/worlds/w/rates?window=3d").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, _, catalog) = get(&f.app, "/api/worlds/w/catalog").await;
    assert_eq!(catalog.as_array().unwrap().len(), 1);
    let (_, _, events) = get(&f.app, "/api/worlds/w/events").await;
    assert_eq!(events[0]["kind"], "player");
    assert_eq!(events[0]["data"]["name"], "cam");
}

#[tokio::test]
async fn stream_sends_current_state_then_updates() {
    let mut f = fixture();
    let res = f.app.clone().oneshot(Request::get("/api/stream?world=w").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.headers()[header::CONTENT_TYPE], "text/event-stream");
    let mut body = res.into_body();
    let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let text = String::from_utf8_lossy(&first);
    assert!(text.starts_with("event: world\ndata: {"), "{text}");
    assert!(text.contains("\"id\":\"w\""));
    f.state.hub().publish(WorldState::new("other"));
    f.state.hub().publish(f.ing.state("w").unwrap().clone());
    let next = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&next).contains("\"id\":\"w\""), "only the requested world is sent");
}

#[tokio::test]
async fn every_viewer_gets_the_same_serialized_update() {
    let mut f = fixture();
    let mut bodies = Vec::new();
    for _ in 0..50 {
        let res =
            f.app.clone().oneshot(Request::get("/api/stream?world=w").body(Body::empty()).unwrap()).await.unwrap();
        let mut body = res.into_body();
        body.frame().await.unwrap().unwrap(); // initial state
        bodies.push(body);
    }
    let (_, _, health) = get(&f.app, "/health").await;
    assert_eq!(health["viewers"], 50);

    let mut direct = f.state.hub().subscribe();
    f.ingest(&[flow(21, 99)]);
    let published = direct.recv().await.unwrap();
    assert!(published.json.contains("\"last_tick\":75600"));
    for body in &mut bodies {
        let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(&frame[..], format!("event: world\ndata: {}\n\n", published.json).as_bytes());
    }
}

#[tokio::test]
async fn a_lagging_viewer_skips_to_the_current_state() {
    let f = fixture();
    let res = f.app.clone().oneshot(Request::get("/api/stream?world=w").body(Body::empty()).unwrap()).await.unwrap();
    let mut body = res.into_body();
    body.frame().await.unwrap().unwrap();
    let mut state = f.state.hub().get("w").unwrap().state.clone();
    for tick in 1..=STREAM_BACKLOG as u64 + 10 {
        state.last_tick = 100_000 + tick;
        f.state.hub().publish(state.clone());
    }
    // The oldest updates were dropped; the stream resumes with the current state rather than stalling.
    let mut last = String::new();
    while !last.contains(&format!("\"last_tick\":{}", state.last_tick)) {
        last = String::from_utf8_lossy(&body.frame().await.unwrap().unwrap().into_data().unwrap()).into_owned();
    }
}

#[tokio::test]
async fn live_edge_queries_run_once_per_update() {
    let mut f = fixture();
    let url = "/api/worlds/w/rates?kind=item&window=10m";
    let (_, _, before) = get(&f.app, url).await;
    // Data written without a publish (as between a commit and its publish) is not seen yet: the cached answer
    // for this revision is reused rather than queried again.
    let records = [parse(&flow(21, 6000)).unwrap()];
    f.ing.apply("w", &records, None).unwrap();
    let (_, _, cached) = get(&f.app, url).await;
    assert_eq!(cached, before);
    f.state.hub().publish(f.ing.state("w").unwrap().clone());
    let (_, _, after) = get(&f.app, url).await;
    assert_ne!(after, before);

    // Same for the live edge of a series, which also carries the state it was computed from.
    let series = "/api/worlds/w/series?kind=item&name=iron-plate&res=1m";
    let (_, headers, body) = get(&f.app, series).await;
    assert_eq!(body["points"].as_array().unwrap().len(), 21);
    assert_eq!(headers[header::ETAG], "\"0.0-75600-3600\"");
}

#[tokio::test]
async fn status_is_republished_when_a_server_goes_quiet() {
    let mut f = fixture();
    f.ing.apply("w", &[], None).unwrap();
    let mut state = f.ing.state("w").unwrap().clone();
    state.last_seen = Some(hub::now_ms());
    f.state.hub().publish(state);
    let mut updates = f.state.hub().subscribe();
    f.state.hub().refresh_at(hub::now_ms());
    assert!(updates.try_recv().is_err(), "nothing changed");
    f.state.hub().refresh_at(hub::now_ms() + 10 * 60_000);
    let update = updates.try_recv().unwrap();
    assert_eq!(update.status, Status::Stale, "cam is still online");
    assert!(update.json.contains("\"status\":\"stale\""));
    f.state.hub().refresh_at(hub::now_ms() + 11 * 60_000);
    assert!(updates.try_recv().is_err(), "published once per change");
}

#[tokio::test]
async fn health_reports_ingest_failures() {
    let f = fixture();
    let (status, _, body) = get(&f.app, "/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["worlds"], 1);
    f.state.hub().ingest_failed("disk on fire".into());
    let (status, _, body) = get(&f.app, "/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["ingest"]["error"], "disk on fire");
    f.state.hub().ingest_ok(None);
    let (status, _, _) = get(&f.app, "/health").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn serves_the_dashboard_with_cache_headers() {
    let dir = tempfile::tempdir().unwrap();
    let web = dir.path().join("web");
    std::fs::create_dir_all(web.join("assets")).unwrap();
    std::fs::write(web.join("index.html"), "<html>dashboard</html>").unwrap();
    std::fs::write(web.join("assets/app-abc123.js"), "console.log(1)").unwrap();
    let path = dir.path().join("t.db");
    drop(crate::db::open_and_migrate(&path).unwrap());
    let app = router(AppState::open(&path, 1, Default::default()).unwrap(), no_planets(), Some(web));

    let res = app.clone().oneshot(Request::get("/assets/app-abc123.js").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
    // Client-side routes fall back to the page, which is always revalidated.
    let res = app.clone().oneshot(Request::get("/some/route").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-cache");
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"<html>dashboard</html>");
    // The API still answers.
    let (status, _, worlds) = get(&app, "/api/worlds").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(worlds, serde_json::json!([]));
}

#[tokio::test]
async fn serves_planet_pictures_from_the_game() {
    let dir = tempfile::tempdir().unwrap();
    let data = crate::planets::tests::install(dir.path());
    let path = dir.path().join("t.db");
    drop(crate::db::open_and_migrate(&path).unwrap());
    let state = AppState::open(&path, 1, Default::default()).unwrap();
    let app = router(state.clone(), Arc::new(Planets::new(Some(data))), None);

    let (status, _, names) = get(&app, "/api/planets").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names, serde_json::json!(["nauvis", "shattered-planet", "vulcanus"]));
    let res = app.clone().oneshot(Request::get("/api/planets/nauvis").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
    let png = res.into_body().collect().await.unwrap().to_bytes();
    assert!(png.starts_with(b"\x89PNG"));
    let (status, _, _) = get(&app, "/api/planets/gleba").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Without the game's files: no planets, and nothing fails.
    let app = router(state, no_planets(), None);
    let (status, _, names) = get(&app, "/api/planets").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names, serde_json::json!([]));
}

#[test]
fn status_from_last_seen() {
    let mut s = WorldState::new("w");
    assert_eq!(status(&s, 0), Status::Unknown);
    s.last_seen = Some(1_000_000);
    // Default interval: one game minute. Running within two intervals plus slack.
    assert_eq!(status(&s, 1_000_000 + 130_000), Status::Running);
    assert_eq!(status(&s, 1_000_000 + 200_000), Status::Idle);
    s.players_online = 2;
    assert_eq!(status(&s, 1_000_000 + 200_000), Status::Stale);
}
