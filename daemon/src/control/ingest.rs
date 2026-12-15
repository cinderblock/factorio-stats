//! Reads the control mod's output into the shared [`GameView`], audits request results, and tells web clients.

use std::sync::Arc;
use std::time::SystemTime;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use tracing::warn;

use super::auth::Role;
use super::db::{self, Who};
use super::protocol::{self, Kind, Record};
use super::view::{ActionDef, EventDef, GameView, Shared, Update};
use crate::tail::{Sink, Source};

pub struct ControlSink {
    conn: Connection,
    shared: Arc<Shared>,
}

/// The view saved by a previous run, or an empty one.
pub fn load_view(conn: &Connection) -> Result<GameView> {
    let json: Option<String> = conn.query_row("SELECT json FROM view WHERE id = 1", [], |r| r.get(0)).optional()?;
    Ok(match json {
        Some(j) => serde_json::from_str(&j).unwrap_or_else(|e| {
            warn!(error = %e, "stored control view unreadable; starting empty");
            GameView::default()
        }),
        None => GameView::default(),
    })
}

fn millis(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn role(v: &Value, default: Role) -> Role {
    v.as_str().and_then(|s| s.parse().ok()).unwrap_or(default)
}

fn signal_key(entry: &Value) -> String {
    let s = &entry["signal"];
    format!(
        "{}/{}/{}",
        s["type"].as_str().unwrap_or("item"),
        s["name"].as_str().unwrap_or(""),
        s["quality"].as_str().unwrap_or("normal")
    )
}

impl ControlSink {
    pub fn new(conn: Connection, shared: Arc<Shared>) -> Self {
        ControlSink { conn, shared }
    }

    /// Apply one record to the view; returns the update to publish, if any.
    fn apply_record(&self, view: &mut GameView, record: &Record, modified_ms: i64) -> Result<Option<Update>> {
        view.tick = view.tick.max(record.tick);
        Ok(match &record.kind {
            Kind::Session { world } => {
                // Everything else is restated by the records that follow.
                *view = GameView { world: Some(world.clone()), tick: record.tick, ..GameView::default() };
                None
            }
            Kind::Heartbeat { players_online, interval, .. } => {
                // The service's watchdog announces running/paused changes.
                view.heartbeat_ms = Some(modified_ms);
                view.heartbeat_interval = *interval;
                view.players_online = *players_online;
                None
            }
            Kind::Registry { actions, events, errors } => {
                view.actions = protocol::object(actions)
                    .into_iter()
                    .filter_map(|(name, def)| match serde_json::from_value::<ActionDef>(normalize_action(def)) {
                        Ok(d) => Some((name, d)),
                        Err(e) => {
                            warn!(action = %name, error = %e, "unreadable action definition");
                            None
                        }
                    })
                    .collect();
                view.events = protocol::object(events)
                    .into_iter()
                    .map(|(topic, def)| {
                        let d = EventDef {
                            description: def["description"].as_str().unwrap_or_default().to_owned(),
                            role: role(&def["role"], Role::Observe),
                        };
                        (topic, d)
                    })
                    .collect();
                view.registry_errors = errors.clone();
                None
            }
            Kind::Links { links } => {
                view.links = protocol::list(links)
                    .iter()
                    .filter_map(|l| Some((l["principal"].as_str()?.to_owned(), l["player"].as_str()?.to_owned())))
                    .collect();
                None
            }
            Kind::Link { event, principal, player, .. } => {
                if let Some(player) = player {
                    let key = (principal.clone(), player.clone());
                    if event == "linked" {
                        view.links.insert(key);
                    } else {
                        view.links.remove(&key);
                    }
                }
                None
            }
            Kind::Lockdown { on } => {
                view.lockdown = *on;
                Some(Update::Status { running: view.running(super::auth::now_ms()), lockdown: *on, tick: view.tick })
            }
            Kind::Result { id, action, principal, ok, result, error } => {
                let who = Who { request_id: id, principal, client: None, action };
                db::audit(
                    &self.conn,
                    &who,
                    "result",
                    &json!({ "ok": ok, "result": result, "error": error, "tick": record.tick, "world": view.world }),
                )?;
                Some(Update::Result {
                    id: id.clone(),
                    principal: principal.clone(),
                    action: action.clone(),
                    ok: *ok,
                    result: result.clone(),
                    error: error.clone(),
                })
            }
            Kind::Signals { channel, full, inputs } => {
                let ch = view.channels.entry(channel.clone()).or_default();
                if *full {
                    ch.inputs.clear();
                }
                let changed = protocol::list(inputs);
                for entry in &changed {
                    let key = signal_key(entry);
                    if entry["count"].as_i64() == Some(0) {
                        ch.inputs.remove(&key);
                    } else {
                        ch.inputs.insert(key, entry.clone());
                    }
                }
                Some(Update::Signals { channel: channel.clone(), inputs: ch.inputs.values().cloned().collect() })
            }
            Kind::Outputs { channel, outputs } => {
                let ch = view.channels.entry(channel.clone()).or_default();
                ch.outputs = protocol::list(outputs);
                Some(Update::Outputs { channel: channel.clone(), outputs: ch.outputs.clone() })
            }
            Kind::Channel { channel, read_role, write_role, outputs } => {
                let ch = view.channels.entry(channel.clone()).or_default();
                ch.read_role = role(&Value::String(read_role.clone()), Role::Observe);
                ch.write_role = role(&Value::String(write_role.clone()), Role::Interact);
                if let Some(outputs) = outputs {
                    ch.outputs = protocol::list(outputs);
                }
                None
            }
            Kind::Event { topic, data } => Some(Update::Event { topic: topic.clone(), data: data.clone() }),
            Kind::Segment { .. } | Kind::Unknown => None,
        })
    }
}

/// The mod writes `params` and `rate` as `{}` when empty; fill in what serde needs.
fn normalize_action(mut def: Value) -> Value {
    if let Some(obj) = def.as_object_mut() {
        if obj.get("rate").is_some_and(|r| r.as_object().is_some_and(|o| o.is_empty())) {
            obj.remove("rate");
        }
        obj.entry("description").or_insert(Value::String(String::new()));
        obj.entry("params").or_insert(json!({}));
    }
    def
}

impl Sink for ControlSink {
    type Record = Record;

    fn parse(line: &str) -> Result<Option<Record>> {
        Ok(protocol::parse(line)?)
    }

    fn offset(&self, path: &str) -> Result<u64> {
        let offset: Option<i64> =
            self.conn.query_row("SELECT offset FROM files WHERE path = ?1", [path], |r| r.get(0)).optional()?;
        Ok(offset.unwrap_or(0) as u64)
    }

    fn forget_file(&self, path: &str) -> Result<()> {
        self.conn.execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(())
    }

    fn apply(&mut self, _world: &str, records: &[Record], source: Source) -> Result<bool> {
        let modified_ms = millis(source.modified);
        let mut view = self.shared.snapshot();
        let tx = self.conn.unchecked_transaction()?;
        let mut updates = Vec::new();
        for record in records {
            if let Some(update) = self.apply_record(&mut view, record, modified_ms)? {
                updates.push(update);
            }
        }
        tx.execute(
            "INSERT INTO files (path, offset) VALUES (?1, ?2) ON CONFLICT (path) DO UPDATE SET offset = excluded.offset",
            params![source.path, source.offset as i64],
        )?;
        tx.execute(
            "INSERT INTO view (id, json) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET json = excluded.json",
            [serde_json::to_string(&view)?],
        )?;
        tx.commit()?;
        let fresh_heartbeat = view.running(super::auth::now_ms());
        self.shared.write(|v| *v = view);
        for update in updates {
            self.shared.publish(update);
        }
        if fresh_heartbeat {
            self.shared.heartbeat.notify_waiters();
        }
        Ok(!records.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::db;

    fn sink() -> (ControlSink, Arc<Shared>) {
        let conn = Connection::open_in_memory().unwrap();
        db::migrate(&conn).unwrap();
        let shared = Arc::new(Shared::new(GameView::default()));
        (ControlSink::new(conn, shared.clone()), shared)
    }

    fn records(lines: &[&str]) -> Vec<Record> {
        lines.iter().map(|l| protocol::parse(l).unwrap().unwrap()).collect()
    }

    fn source(modified: SystemTime) -> Source<'static> {
        Source { path: "w/a.jsonl", offset: 10, live: true, modified }
    }

    const SESSION: &[&str] = &[
        r#"{"type":"session","world":"w","tick":0}"#,
        r#"{"type":"registry","actions":{"fctl.chat":{"description":"chat","role":"interact","as_player":false,"params":{"text":{"type":"string"}},"rate":{"per_minute":30,"burst":5}},"fctl.ping":{"role":"observe","as_player":false,"params":{}}},"events":{},"errors":{},"tick":0}"#,
        r#"{"type":"links","links":[{"principal":"web","index":1,"player":"alice"}],"tick":0}"#,
        r#"{"type":"lockdown","on":false,"tick":0}"#,
        r#"{"type":"channel","channel":"a","read_role":"observe","write_role":"admin","outputs":{},"tick":0}"#,
    ];

    #[test]
    fn session_records_build_the_view() {
        let (mut sink, shared) = sink();
        sink.apply("w", &records(SESSION), source(SystemTime::now())).unwrap();
        let view = shared.snapshot();
        assert_eq!(view.world.as_deref(), Some("w"));
        assert_eq!(view.actions["fctl.chat"].role, Role::Interact);
        assert_eq!(view.actions["fctl.chat"].rate.as_ref().unwrap().burst, 5.0);
        assert_eq!(view.actions["fctl.ping"].rate, None);
        assert!(view.linked("web", "alice"));
        assert_eq!(view.channels["a"].write_role, Role::Admin);
        assert!(!view.running(super::super::auth::now_ms()), "no heartbeat yet");
        assert_eq!(load_view(&sink.conn).unwrap(), view, "saved with the offsets");
        assert_eq!(sink.offset("w/a.jsonl").unwrap(), 10);
    }

    #[test]
    fn heartbeats_from_old_files_do_not_count_as_running() {
        let (mut sink, shared) = sink();
        let beat = records(&[r#"{"type":"heartbeat","ticks_played":60,"players_online":1,"queued":0,"tick":60}"#]);
        sink.apply("w", &beat, source(SystemTime::now() - std::time::Duration::from_secs(60))).unwrap();
        assert!(!shared.read(|v| v.running(super::super::auth::now_ms())));
        sink.apply("w", &beat, source(SystemTime::now())).unwrap();
        assert!(shared.read(|v| v.running(super::super::auth::now_ms())));

        // A long heartbeat interval stretches the window.
        let slow = records(&[
            r#"{"type":"heartbeat","ticks_played":60,"players_online":1,"queued":0,"interval":600,"tick":60}"#,
        ]);
        sink.apply("w", &slow, source(SystemTime::now() - std::time::Duration::from_secs(15))).unwrap();
        assert!(shared.read(|v| v.running(super::super::auth::now_ms())), "due every 10 s; two missed after 21 s");
        assert_eq!(shared.read(|v| v.heartbeat_fresh()), std::time::Duration::from_secs(21));
    }

    #[test]
    fn signals_track_deltas_and_results_are_audited() {
        let (mut sink, shared) = sink();
        let mut rx = shared.updates.subscribe();
        sink.apply(
            "w",
            &records(&[
                r#"{"type":"signals","channel":"a","full":true,"inputs":[{"signal":{"type":"item","name":"iron-plate"},"count":3},{"signal":{"type":"item","name":"coal"},"count":1}],"tick":10}"#,
                r#"{"type":"signals","channel":"a","full":false,"inputs":[{"signal":{"type":"item","name":"coal"},"count":0},{"signal":{"type":"item","name":"iron-plate"},"count":4}],"tick":20}"#,
                r#"{"type":"result","id":"r1","action":"fctl.chat","principal":"web","ok":true,"tick":21}"#,
            ]),
            source(SystemTime::now()),
        )
        .unwrap();
        let inputs = shared.read(|v| v.channels["a"].inputs.clone());
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs["item/iron-plate/normal"]["count"], 4);
        let rows = db::audit_rows(&sink.conn, None, Some("r1"), 10).unwrap();
        assert_eq!(rows[0].kind, "result");
        assert_eq!(rows[0].detail["tick"], 21);
        assert!(matches!(rx.try_recv().unwrap(), Update::Signals { .. }));
        assert!(matches!(rx.try_recv().unwrap(), Update::Signals { .. }));
        assert!(matches!(rx.try_recv().unwrap(), Update::Result { ok: true, .. }));
    }
}
