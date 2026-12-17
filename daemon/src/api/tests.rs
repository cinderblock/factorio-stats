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
    updates: broadcast::Sender<String>,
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
    for minute in 1..=20u64 {
        lines.push(format!(
            r#"{{"type":"flow","tick":{},"surface":"nauvis","kind":"item","full":false,"input":{{"normal":{{"iron-plate":{}}}}},"output":{{}}}}"#,
            minute * 3600,
            minute * 60
        ));
    }
    let records: Vec<_> = lines.iter().map(|l| parse(l).unwrap()).collect();
    ing.apply("w", &records, None).unwrap();
    let (updates, _) = broadcast::channel(16);
    let app = router(AppState::new(crate::db::open(&path).unwrap(), updates.clone()), None);
    Fixture { _dir: dir, app, updates }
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
    assert!(body["error"].as_str().unwrap().contains("1m"));
    let (status, _, _) = get(&f.app, "/api/worlds/w/series?kind=item&name=x&from=10&to=5").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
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
    let f = fixture();
    let res = f.app.clone().oneshot(Request::get("/api/stream?world=w").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.headers()[header::CONTENT_TYPE], "text/event-stream");
    let mut body = res.into_body();
    let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let text = String::from_utf8_lossy(&first);
    assert!(text.starts_with("event: world\ndata: {"), "{text}");
    assert!(text.contains("\"id\":\"w\""));
    f.updates.send("other".into()).unwrap();
    f.updates.send("w".into()).unwrap();
    let next = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&next).contains("\"id\":\"w\""), "only the requested world is sent");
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
    let (updates, _) = broadcast::channel(1);
    let app = router(AppState::new(crate::db::open(&path).unwrap(), updates), Some(web));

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
    // Unknown API paths are JSON 404s, not the page.
    let (status, _, body) = get(&app, "/api/control/status").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "not_found");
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
