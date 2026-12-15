use axum::body::Body;
use axum::http::{HeaderMap, Request};
use http_body_util::BodyExt;
use rusqlite::Connection;
use tower::ServiceExt;

use super::*;
use crate::control::service::Settings;
use crate::control::service::tests::{FakeLink, game};
use crate::control::view::{Channel, Shared};

struct Fixture {
    app: Router,
    control: Arc<Control<Arc<FakeLink>>>,
    link: Arc<FakeLink>,
    tokens: std::collections::HashMap<&'static str, String>,
}

fn fixture() -> Fixture {
    let conn = Connection::open_in_memory().unwrap();
    db::migrate(&conn).unwrap();
    let mut tokens = std::collections::HashMap::new();
    for (name, role) in [("watcher", Role::Observe), ("web", Role::Interact), ("ops", Role::Admin)] {
        tokens.insert(name, auth::create(&conn, name, role, None).unwrap());
    }
    let mut view = game();
    view.channels.insert("public".into(), Channel::default());
    view.channels
        .insert("secret".into(), Channel { read_role: Role::Admin, write_role: Role::Admin, ..Channel::default() });
    let link = Arc::new(FakeLink::default());
    let control = Arc::new(Control::new(
        link.clone(),
        Arc::new(Shared::new(view)),
        conn,
        Settings { paused_hold: Duration::from_millis(100) },
    ));
    Fixture { app: router(control.clone()), control, link, tokens }
}

impl Fixture {
    async fn call(
        &self,
        who: Option<&str>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(who) = who {
            req = req.header(header::AUTHORIZATION, format!("Bearer {}", self.tokens[who]));
        }
        let req = match body {
            Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
        (status, headers, json)
    }
}

#[tokio::test]
async fn every_route_needs_a_valid_token() {
    let f = fixture();
    for (method, uri) in [
        ("GET", "/api/control/status"),
        ("GET", "/api/control/actions"),
        ("POST", "/api/control/actions/fctl.ping"),
        ("GET", "/api/control/channels"),
        ("GET", "/api/control/channels/public"),
        ("PUT", "/api/control/channels/public/outputs"),
        ("GET", "/api/control/requests/x"),
        ("GET", "/api/control/stream"),
    ] {
        let (status, headers, body) = f.call(None, method, uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        assert_eq!(headers[header::WWW_AUTHENTICATE], "Bearer");
        assert_eq!(body["code"], "unauthorized");
    }
    let req = Request::get("/api/control/status").header(header::AUTHORIZATION, "Bearer fctl_00").body(Body::empty());
    assert_eq!(f.app.clone().oneshot(req.unwrap()).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    f.control.with_db(|c| auth::revoke(c, "web")).await.unwrap();
    assert_eq!(f.call(Some("web"), "GET", "/api/control/status", None).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn status_and_actions() {
    let f = fixture();
    let (status, _, body) = f.call(Some("web"), "GET", "/api/control/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["running"], true);
    assert_eq!(body["principal"]["name"], "web");
    assert_eq!(body["linked_players"], json!(["alice"]));
    let (_, _, actions) = f.call(Some("web"), "GET", "/api/control/actions", None).await;
    let allowed =
        |name: &str| actions.as_array().unwrap().iter().find(|a| a["name"] == name).unwrap()["allowed"].clone();
    assert_eq!(allowed("fctl.chat"), true);
    assert_eq!(allowed("chaos.meteor"), false);
    assert_eq!(actions[0]["args"]["type"], "object");
}

#[tokio::test]
async fn submits_and_looks_up_requests() {
    let f = fixture();
    let (status, _, ack) =
        f.call(Some("web"), "POST", "/api/control/actions/fctl.chat", Some(json!({ "args": { "text": "hi" } }))).await;
    assert_eq!(status, StatusCode::OK, "{ack}");
    assert_eq!(ack["status"], "done");
    let id = ack["id"].as_str().unwrap();
    let (status, _, trail) = f.call(Some("web"), "GET", &format!("/api/control/requests/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(trail["action"], "fctl.chat");
    assert_eq!(trail["trail"][0]["kind"], "submitted");
    assert_eq!(trail["trail"][1]["kind"], "ack");
    assert_eq!(
        f.call(Some("watcher"), "GET", &format!("/api/control/requests/{id}"), None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(f.call(Some("ops"), "GET", &format!("/api/control/requests/{id}"), None).await.0, StatusCode::OK);

    let (status, _, body) = f.call(Some("web"), "POST", "/api/control/actions/chaos.meteor", Some(json!({}))).await;
    assert_eq!((status, body["code"].as_str()), (StatusCode::FORBIDDEN, Some("forbidden")));
    let (status, _, _) =
        f.call(Some("web"), "POST", "/api/control/actions/fctl.chat", Some(json!({ "bogus": 1 }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "unknown body fields are refused");

    // fctl.chat allows a burst of 2 (see `game`).
    f.call(Some("web"), "POST", "/api/control/actions/fctl.chat", Some(json!({}))).await;
    let (status, headers, body) = f.call(Some("web"), "POST", "/api/control/actions/fctl.chat", Some(json!({}))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(headers[header::RETRY_AFTER], "1");

    f.link.reply(Ok(json!({ "v": 1, "tick": 1, "acks": [] }).to_string()));
    let (status, _, _) = f.call(Some("web"), "POST", "/api/control/actions/fctl.ping", Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn mod_refusals_and_queueing_map_to_statuses() {
    let f = fixture();
    for (mod_status, http) in [("queued", StatusCode::ACCEPTED), ("rejected", StatusCode::UNPROCESSABLE_ENTITY)] {
        f.link.reply(Ok(json!({ "v": 1, "tick": 1, "acks": [{ "id": "$ID", "status": mod_status }] }).to_string()));
        let (got, _, body) = f.call(Some("ops"), "POST", "/api/control/actions/fctl.ping", Some(json!({}))).await;
        assert_eq!(got, http, "{body}");
        assert_eq!(body["status"], mod_status);
    }
}

#[tokio::test]
async fn channels_respect_read_and_write_roles() {
    let f = fixture();
    let (_, _, list) = f.call(Some("web"), "GET", "/api/control/channels", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert_eq!(f.call(Some("web"), "GET", "/api/control/channels/secret", None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.call(Some("ops"), "GET", "/api/control/channels/secret", None).await.0, StatusCode::OK);
    let (_, _, unknown) = f.call(Some("web"), "GET", "/api/control/channels/new", None).await;
    assert_eq!(unknown["inputs"], json!([]));

    f.control.shared.write(|v| {
        v.actions
            .insert("fctl.signals.set".into(), crate::control::service::tests::action(Role::Interact, false, None));
    });
    let signals = json!({ "signals": [{ "signal": { "name": "iron-plate" }, "count": 5 }] });
    let (status, _, body) =
        f.call(Some("web"), "PUT", "/api/control/channels/public/outputs", Some(signals.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sent = &f.link.sent()[0]["batch"][0];
    assert_eq!(sent["action"], "fctl.signals.set");
    assert_eq!(sent["args"], json!({ "channel": "public", "signals": signals["signals"] }));
    let (status, _, body) = f.call(Some("web"), "PUT", "/api/control/channels/secret/outputs", Some(signals)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(f.link.sent().len(), 1);
}

#[tokio::test]
async fn the_stream_shows_each_caller_what_it_may_see() {
    let f = fixture();
    let req = Request::get("/api/control/stream")
        .header(header::AUTHORIZATION, format!("Bearer {}", f.tokens["web"]))
        .body(Body::empty())
        .unwrap();
    let res = f.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let mut body = res.into_body().into_data_stream();
    let mut next = async || {
        let chunk = tokio::time::timeout(Duration::from_secs(2), body.next()).await.unwrap().unwrap().unwrap();
        String::from_utf8(chunk.to_vec()).unwrap()
    };
    assert!(next().await.starts_with("event: status\n"));
    let result = |principal: &str| Update::Result {
        id: format!("{principal}-1"),
        principal: principal.into(),
        action: "fctl.chat".into(),
        ok: true,
        result: None,
        error: None,
    };
    let shared = &f.control.shared;
    shared.publish(result("ops"));
    shared.publish(Update::Signals { channel: "secret".into(), inputs: vec![] });
    shared.publish(Update::Event { topic: "undeclared".into(), data: None });
    shared.publish(result("web"));
    shared.publish(Update::Signals { channel: "public".into(), inputs: vec![] });
    let got = next().await;
    assert!(got.starts_with("event: result\n") && got.contains("web-1"), "{got}");
    let got = next().await;
    assert!(got.starts_with("event: signals\n") && got.contains("public"), "{got}");
}
