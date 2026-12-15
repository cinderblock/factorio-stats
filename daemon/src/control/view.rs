//! The daemon's view of the game, built from the control mod's records: which actions exist, whether the game is
//! running, links, lockdown and channels. Each game session restates all of it, and the view is also stored
//! with the read offsets, so a daemon restart picks up where it left off.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, broadcast};

use super::auth::Role;

/// The game counts as running while heartbeats keep arriving: one is due every `interval` ticks (60 by default,
/// one per second), and the game is paused or stopped once two are missing. Never less than this.
pub const HEARTBEAT_FRESH: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Rate {
    pub per_minute: f64,
    pub burst: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActionDef {
    pub description: String,
    pub role: Role,
    #[serde(default)]
    pub as_player: bool,
    pub params: Value,
    pub rate: Option<Rate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventDef {
    pub description: String,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Channel {
    /// Current inputs, by `type/name/quality`.
    pub inputs: BTreeMap<String, Value>,
    pub outputs: Vec<Value>,
    pub read_role: Role,
    pub write_role: Role,
}

impl Default for Channel {
    fn default() -> Self {
        Channel { inputs: BTreeMap::new(), outputs: Vec::new(), read_role: Role::Observe, write_role: Role::Interact }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GameView {
    pub world: Option<String>,
    pub tick: u64,
    /// Wall-clock time (ms) the last heartbeat was written, from its file's modification time.
    pub heartbeat_ms: Option<i64>,
    /// Ticks between heartbeats, from the last one.
    pub heartbeat_interval: Option<u32>,
    pub players_online: u32,
    pub actions: BTreeMap<String, ActionDef>,
    pub events: BTreeMap<String, EventDef>,
    pub registry_errors: Value,
    pub lockdown: bool,
    /// (principal, player name)
    pub links: BTreeSet<(String, String)>,
    pub channels: BTreeMap<String, Channel>,
}

impl GameView {
    pub fn running(&self, now_ms: i64) -> bool {
        self.heartbeat_ms.is_some_and(|t| now_ms - t < self.heartbeat_fresh().as_millis() as i64)
    }

    /// How old the last heartbeat may be while the game still counts as running.
    pub fn heartbeat_fresh(&self) -> Duration {
        let interval = Duration::from_secs_f64(f64::from(self.heartbeat_interval.unwrap_or(60)) / 60.0);
        HEARTBEAT_FRESH.max(interval * 2 + Duration::from_secs(1))
    }

    pub fn linked(&self, principal: &str, player: &str) -> bool {
        self.links.contains(&(principal.to_owned(), player.to_owned()))
    }
}

/// Something web clients may want to hear about, as soon as the daemon reads it.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Update {
    Result { id: String, principal: String, action: String, ok: bool, result: Option<Value>, error: Option<Value> },
    Signals { channel: String, inputs: Vec<Value> },
    Outputs { channel: String, outputs: Vec<Value> },
    Event { topic: String, data: Option<Value> },
    Status { running: bool, lockdown: bool, tick: u64 },
}

/// The view, shared between the ingest thread (writer) and the API (readers).
pub struct Shared {
    view: RwLock<GameView>,
    pub updates: broadcast::Sender<Update>,
    /// Signalled whenever a fresh heartbeat arrives, to release requests held while the game was paused.
    pub heartbeat: Notify,
}

impl Shared {
    pub fn new(view: GameView) -> Self {
        let (updates, _) = broadcast::channel(1024);
        Shared { view: RwLock::new(view), updates, heartbeat: Notify::new() }
    }

    pub fn read<T>(&self, f: impl FnOnce(&GameView) -> T) -> T {
        f(&self.view.read().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn write<T>(&self, f: impl FnOnce(&mut GameView) -> T) -> T {
        f(&mut self.view.write().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn snapshot(&self) -> GameView {
        self.read(Clone::clone)
    }

    pub fn publish(&self, update: Update) {
        // No subscribers is fine.
        let _ = self.updates.send(update);
    }
}
