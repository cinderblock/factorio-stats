use std::collections::VecDeque;

use super::*;
use crate::control::view::{ActionDef, GameView, Rate};

/// Replies with scripted answers (or runs everything) and remembers what it was sent.
#[derive(Default)]
pub(crate) struct FakeLink {
    pub sent: Mutex<Vec<String>>,
    pub replies: Mutex<VecDeque<Result<String, LinkError>>>,
}

impl FakeLink {
    pub(crate) fn reply(&self, r: Result<String, LinkError>) {
        self.replies.lock().unwrap().push_back(r);
    }

    pub(crate) fn sent(&self) -> Vec<Value> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|c| serde_json::from_str(c.strip_prefix("/fctl ").unwrap()).unwrap())
            .collect()
    }
}

impl GameLink for Arc<FakeLink> {
    async fn send(&self, command: &str) -> Result<String, LinkError> {
        self.sent.lock().unwrap().push(command.to_owned());
        let envelope: Value = serde_json::from_str(command.strip_prefix("/fctl ").unwrap()).unwrap();
        let id = envelope["batch"][0]["id"].as_str().unwrap().to_owned();
        let next = self.replies.lock().unwrap().pop_front();
        match next {
            // Scripted replies say `$ID` for the request's id.
            Some(r) => r.map(|reply| reply.replace("$ID", &id)),
            // Otherwise answer like the mod: run it.
            None => Ok(json!({ "v": 1, "tick": 100, "acks": [{ "id": id, "status": "done", "result": { "ok": 1 } }] })
                .to_string()),
        }
    }
}

pub(crate) fn action(role: Role, as_player: bool, rate: Option<Rate>) -> ActionDef {
    ActionDef { description: String::new(), role, as_player, params: json!({}), rate }
}

pub(crate) fn game() -> GameView {
    let mut view = GameView { world: Some("w".into()), tick: 50, heartbeat_ms: Some(now_ms()), ..GameView::default() };
    view.actions.insert("fctl.ping".into(), action(Role::Observe, false, None));
    view.actions.insert("fctl.chat".into(), action(Role::Interact, false, Some(Rate { per_minute: 60.0, burst: 2.0 })));
    view.actions.insert("fctl.say".into(), action(Role::Player, true, None));
    view.actions.insert("chaos.meteor".into(), action(Role::Admin, false, None));
    view.links.insert(("web".into(), "alice".into()));
    view
}

fn control(view: GameView, hold: Duration) -> (Arc<Control<Arc<FakeLink>>>, Arc<FakeLink>) {
    let conn = Connection::open_in_memory().unwrap();
    db::migrate(&conn).unwrap();
    let link = Arc::new(FakeLink::default());
    let shared = Arc::new(Shared::new(view));
    (Arc::new(Control::new(link.clone(), shared, conn, Settings { paused_hold: hold })), link)
}

fn principal(name: &str, role: Role, actions: Option<&[&str]>) -> Principal {
    Principal { name: name.into(), role, actions: actions.map(|a| a.iter().map(|s| s.to_string()).collect()) }
}

fn submit(args: Value) -> Submit {
    Submit { args: Some(args), as_player: None }
}

async fn kinds(c: &Control<Arc<FakeLink>>) -> Vec<String> {
    let mut rows = c.with_db(|db| db::audit_rows(db, None, None, 100)).await.unwrap();
    rows.reverse();
    rows.into_iter().map(|r| r.kind).collect()
}

#[tokio::test]
async fn sends_an_envelope_and_audits_the_ack() {
    let (c, link) = control(game(), Duration::from_secs(1));
    let p = principal("web", Role::Interact, None);
    let ack = c.submit(&p, Some("127.0.0.1"), "fctl.chat", submit(json!({ "text": "hi" }))).await.unwrap();
    assert_eq!(ack.status, AckStatus::Done);
    assert_eq!(ack.result, Some(json!({ "ok": 1 })));
    let sent = link.sent();
    let req = &sent[0]["batch"][0];
    assert_eq!(sent[0]["v"], 1);
    assert_eq!(req["id"], ack.id);
    assert_eq!(req["actor"], json!({ "principal": "web", "role": "interact", "player": null }));
    assert_eq!(req["args"], json!({ "text": "hi" }));
    assert_eq!(req["expires"], 50 + EXPIRES_TICKS);
    assert_eq!(kinds(&c).await, ["submitted", "ack"]);
    let rows = c.with_db(|db| db::audit_rows(db, Some("web"), None, 10)).await.unwrap();
    assert_eq!(rows[1].client.as_deref(), Some("127.0.0.1"));
    assert_eq!(rows[1].detail["request"]["args"]["text"], "hi");
}

#[tokio::test]
async fn refusals_are_decided_before_sending_and_audited() {
    let mut view = game();
    let (c, link) = control(view.clone(), Duration::from_secs(1));
    let code = |r: Result<Ack, ControlError>| r.unwrap_err().code();
    let interact = principal("web", Role::Interact, None);
    let admin = principal("ops", Role::Admin, None);
    assert_eq!(code(c.submit(&interact, None, "nope", submit(json!({}))).await), "not_found");
    assert_eq!(code(c.submit(&interact, None, "chaos.meteor", submit(json!({}))).await), "forbidden");
    let narrow = principal("bot", Role::Admin, Some(&["fctl.c*"]));
    assert_eq!(code(c.submit(&narrow, None, "fctl.ping", submit(json!({}))).await), "not_allowed");
    assert_eq!(code(c.submit(&interact, None, "fctl.chat", submit(json!([1]))).await), "invalid_args");
    // Acting as a player needs a link the player made, except for admins.
    let player = principal("web", Role::Player, None);
    let say = |who: &str| Submit { args: None, as_player: Some(who.into()) };
    assert_eq!(code(c.submit(&player, None, "fctl.say", say("bob")).await), "not_linked");
    assert_eq!(code(c.submit(&player, None, "fctl.say", submit(json!({}))).await), "invalid_args");
    assert_eq!(code(c.submit(&interact, None, "fctl.chat", say("alice")).await), "invalid_args");
    assert!(c.submit(&player, None, "fctl.say", say("alice")).await.is_ok());
    assert!(c.submit(&admin, None, "fctl.say", say("bob")).await.is_ok());
    assert_eq!(link.sent().len(), 2);
    assert_eq!(link.sent()[0]["batch"][0]["actor"]["player"], "alice");

    view.lockdown = true;
    c.shared.write(|v| *v = view);
    assert_eq!(code(c.submit(&admin, None, "chaos.meteor", submit(json!({}))).await), "lockdown");
    assert!(c.submit(&admin, None, "fctl.ping", submit(json!({}))).await.is_ok(), "observe still works");
    assert_eq!(kinds(&c).await.iter().filter(|k| *k == "denied").count(), 8);
}

#[tokio::test]
async fn rate_limits_per_principal() {
    let (c, link) = control(game(), Duration::from_secs(1));
    let a = principal("a", Role::Interact, None);
    let b = principal("b", Role::Interact, None);
    for _ in 0..2 {
        c.submit(&a, None, "fctl.chat", submit(json!({}))).await.unwrap();
    }
    let err = c.submit(&a, None, "fctl.chat", submit(json!({}))).await.unwrap_err();
    assert!(matches!(err, ControlError::RateLimited(d) if d <= Duration::from_secs(1)), "{err:?}");
    c.submit(&b, None, "fctl.chat", submit(json!({}))).await.unwrap();
    assert_eq!(link.sent().len(), 3);
}

#[tokio::test]
async fn holds_requests_while_paused() {
    let mut view = game();
    view.heartbeat_ms = Some(now_ms() - 60_000);
    let (c, link) = control(view, Duration::from_millis(150));
    let p = principal("web", Role::Interact, None);
    let err = c.submit(&p, None, "fctl.chat", submit(json!({}))).await.unwrap_err();
    assert_eq!(err.code(), "game_paused");
    assert!(link.sent().is_empty(), "nothing may reach a paused game: each command would step it a tick");
    assert_eq!(kinds(&c).await, ["submitted", "failed"]);

    // A heartbeat during the hold releases it.
    let shared = c.shared.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        shared.write(|v| v.heartbeat_ms = Some(now_ms()));
        shared.heartbeat.notify_waiters();
    });
    let ack = c.submit(&p, None, "fctl.chat", submit(json!({}))).await.unwrap();
    assert_eq!(ack.status, AckStatus::Done);
}

#[tokio::test]
async fn resends_once_with_the_same_id_after_a_lost_reply() {
    let (c, link) = control(game(), Duration::from_secs(1));
    link.reply(Err(LinkError::Unavailable("reset".into())));
    link.reply(Ok(json!({ "v": 1, "tick": 7, "acks": [{ "id": "?", "status": "duplicate", "tick": 6 }] }).to_string()));
    let p = principal("web", Role::Observe, None);
    // The scripted ack has the wrong id, so it's not ours: a protocol error, not a silent success.
    assert_eq!(c.submit(&p, None, "fctl.ping", submit(json!({}))).await.unwrap_err().code(), "link_unavailable");
    let sent = link.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);

    link.reply(Err(LinkError::Unavailable("reset".into())));
    link.reply(Err(LinkError::Unavailable("still down".into())));
    let err = c.submit(&p, None, "fctl.ping", submit(json!({}))).await.unwrap_err();
    assert_eq!(err.code(), "link_unavailable");
    assert_eq!(link.sent().len(), 4, "one resend, no more");

    link.reply(Err(LinkError::Config("wrong password".into())));
    assert_eq!(c.submit(&p, None, "fctl.ping", submit(json!({}))).await.unwrap_err().code(), "link_unavailable");
    assert_eq!(link.sent().len(), 5, "config errors are not retried");
}

#[test]
fn parses_mod_replies() {
    let ack = parse_reply(
        "x",
        r#"{"v":1,"tick":9,"acks":[{"id":"x","status":"rejected","code":"busy","error":"queue full"}]}"#,
    )
    .unwrap();
    assert_eq!(ack.status, AckStatus::Rejected);
    assert_eq!(ack.code.as_deref(), Some("busy"));
    assert_eq!(parse_reply("x", r#"{"v":1,"tick":9,"error":"bad_json"}"#).unwrap_err().code(), "internal");
    assert_eq!(parse_reply("x", "Unknown command").unwrap_err().code(), "link_unavailable");
}
