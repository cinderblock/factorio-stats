//! Requests from the web to the game: authorize, rate-limit, audit, hold while the game is paused, and send.
//!
//! The daemon checks everything it can know (role, allowlist, links, lockdown, rate) so most refusals never
//! reach the game; the mod checks it all again, deterministically, because only it knows the game's state.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{info, warn};

use super::auth::{Principal, Role, now_ms};
use super::db::{self, Who};
use super::limits::{self, Limiter};
use super::link::{GameLink, LinkError};
use super::view::{Shared, Update};

/// The envelope version the mod speaks.
pub const PROTOCOL: u32 = 1;

/// Requests the mod has not run within this many ticks of arriving are dropped as `expired` (one game minute).
pub const EXPIRES_TICKS: u64 = 3600;

/// Largest `args` accepted, as JSON. The mod caps `json` parameters at 16 KiB.
pub const MAX_ARGS_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone)]
pub struct Settings {
    /// How long to hold a request while the game is paused before failing it with `game_paused`.
    pub paused_hold: Duration,
}

/// What the web asks for.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submit {
    #[serde(default)]
    pub args: Option<Value>,
    /// Player name to act as, for actions that act as a player.
    #[serde(default)]
    pub as_player: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckStatus {
    /// Ran in the game; `result` holds what the action returned.
    Done,
    /// Waiting in the mod's queue; the result arrives on the stream.
    Queued,
    /// Already received (a resend after a lost reply); the result arrives on the stream.
    Duplicate,
    /// Refused by the mod; `code` says why.
    Rejected,
    /// The action raised an error.
    Failed,
}

/// The mod's answer to one request, with the daemon's request id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ack {
    pub id: String,
    pub status: AckStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// For duplicates: the tick the first copy arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("{0}")]
    NotFound(String),
    #[error("{message}")]
    Forbidden { code: &'static str, message: String },
    #[error("{0}")]
    BadRequest(String),
    #[error("rate limited; retry in {0:?}")]
    RateLimited(Duration),
    #[error("the game is paused (nobody online?); held for {0:?}")]
    Paused(Duration),
    #[error("no game session seen yet")]
    NoGame,
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Internal(String),
}

impl ControlError {
    pub fn code(&self) -> &'static str {
        match self {
            ControlError::NotFound(_) => "not_found",
            ControlError::Forbidden { code, .. } => code,
            ControlError::BadRequest(_) => "invalid_args",
            ControlError::RateLimited(_) => "rate_limited",
            ControlError::Paused(_) => "game_paused",
            ControlError::NoGame => "no_game",
            ControlError::Unavailable(_) => "link_unavailable",
            ControlError::Internal(_) => "internal",
        }
    }
}

impl From<anyhow::Error> for ControlError {
    fn from(e: anyhow::Error) -> Self {
        ControlError::Internal(format!("{e:#}"))
    }
}

fn forbidden(code: &'static str, message: impl Into<String>) -> ControlError {
    ControlError::Forbidden { code, message: message.into() }
}

pub struct Control<L> {
    link: L,
    pub shared: Arc<Shared>,
    db: Arc<Mutex<Connection>>,
    limiter: Mutex<Limiter>,
    settings: Settings,
}

impl<L: GameLink> Control<L> {
    pub fn new(link: L, shared: Arc<Shared>, db: Connection, settings: Settings) -> Self {
        Control { link, shared, db: Arc::new(Mutex::new(db)), limiter: Mutex::default(), settings }
    }

    /// Run a query on the control database, on the blocking pool.
    pub async fn with_db<T, F>(&self, f: F) -> Result<T, ControlError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> anyhow::Result<T> + Send + 'static,
    {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || f(&db.lock().unwrap_or_else(|e| e.into_inner())))
            .await
            .map_err(|e| ControlError::Internal(e.to_string()))?
            .map_err(ControlError::from)
    }

    async fn audit(&self, who: &Who<'_>, kind: &'static str, detail: Value) -> Result<(), ControlError> {
        let (request_id, principal, client, action) =
            (who.request_id.to_owned(), who.principal.to_owned(), who.client.map(str::to_owned), who.action.to_owned());
        self.with_db(move |c| {
            db::audit(
                c,
                &Who { request_id: &request_id, principal: &principal, client: client.as_deref(), action: &action },
                kind,
                &detail,
            )
        })
        .await
    }

    /// Ask the game to run `action`. Refusals the daemon can decide are audited as `denied` and returned as
    /// errors; anything that reached the game comes back as the mod's [`Ack`].
    pub async fn submit(
        &self,
        principal: &Principal,
        client: Option<&str>,
        action: &str,
        submit: Submit,
    ) -> Result<Ack, ControlError> {
        let id = uuid::Uuid::now_v7().to_string();
        let who = Who { request_id: &id, principal: &principal.name, client, action };
        let args = submit.args.unwrap_or_else(|| json!({}));
        let request = json!({ "args": args, "as_player": submit.as_player });
        match self.check(principal, action, &args, submit.as_player.as_deref()) {
            Ok(()) => {}
            Err(e) => {
                self.audit(&who, "denied", json!({ "request": request, "code": e.code(), "error": e.to_string() }))
                    .await?;
                return Err(e);
            }
        }
        self.audit(&who, "submitted", json!({ "request": request })).await?;
        let sent = self.send(principal, &id, action, args, submit.as_player).await;
        match &sent {
            Ok(ack) => self.audit(&who, "ack", serde_json::to_value(ack).unwrap_or_default()).await?,
            Err(e) => self.audit(&who, "failed", json!({ "code": e.code(), "error": e.to_string() })).await?,
        }
        sent
    }

    /// Everything the daemon can decide on its own, before anything is sent.
    fn check(
        &self,
        principal: &Principal,
        action: &str,
        args: &Value,
        as_player: Option<&str>,
    ) -> Result<(), ControlError> {
        let view = self.shared.snapshot();
        if view.world.is_none() {
            return Err(ControlError::NoGame);
        }
        let def = view.actions.get(action).ok_or_else(|| ControlError::NotFound(format!("unknown action {action}")))?;
        if !principal.may_call(action) {
            return Err(forbidden("not_allowed", format!("this token may not call {action}")));
        }
        if principal.role < def.role {
            return Err(forbidden("forbidden", format!("{action} needs role {}", def.role.as_str())));
        }
        if view.lockdown && def.role != Role::Observe {
            return Err(forbidden("lockdown", "an in-game admin locked web control down"));
        }
        if !args.is_object() {
            return Err(ControlError::BadRequest("args must be an object".into()));
        }
        if args.to_string().len() > MAX_ARGS_BYTES {
            return Err(ControlError::BadRequest(format!("args must be at most {MAX_ARGS_BYTES} bytes of JSON")));
        }
        // The signal built-ins check channel roles in the game too; refuse early what we already know.
        if let ("fctl.signals.set" | "fctl.signals.get", Some(name)) = (action, args["channel"].as_str()) {
            let (read, write) =
                view.channels.get(name).map_or((Role::Observe, Role::Interact), |ch| (ch.read_role, ch.write_role));
            let (needed, verb) = if action == "fctl.signals.set" { (write, "write") } else { (read, "read") };
            if principal.role < needed {
                return Err(forbidden("forbidden", format!("channel {name} needs role {} to {verb}", needed.as_str())));
            }
        }
        match (def.as_player, as_player) {
            (true, None) => return Err(ControlError::BadRequest(format!("{action} needs as_player"))),
            (false, Some(_)) => return Err(ControlError::BadRequest(format!("{action} does not act as a player"))),
            (true, Some(player)) if principal.role < Role::Admin && !view.linked(&principal.name, player) => {
                return Err(forbidden(
                    "not_linked",
                    format!("{player} has not linked {} (/fctl link)", principal.name),
                ));
            }
            _ => {}
        }
        let rate = def.rate.clone().unwrap_or_else(|| limits::default_rate(def.role));
        self.limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take(&principal.name, action, &rate, Instant::now())
            .map_err(ControlError::RateLimited)
    }

    /// Wait until the game is running (fresh heartbeats), up to the paused hold.
    async fn wait_running(&self) -> Result<(), ControlError> {
        let deadline = tokio::time::Instant::now() + self.settings.paused_hold;
        loop {
            let notified = self.shared.heartbeat.notified();
            tokio::pin!(notified);
            // Register before checking, so a heartbeat between the check and the wait is not missed.
            notified.as_mut().enable();
            if self.shared.read(|v| v.running(now_ms())) {
                return Ok(());
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Err(ControlError::Paused(self.settings.paused_hold));
            }
        }
    }

    async fn send(
        &self,
        principal: &Principal,
        id: &str,
        action: &str,
        args: Value,
        as_player: Option<String>,
    ) -> Result<Ack, ControlError> {
        self.wait_running().await?;
        let tick = self.shared.read(|v| v.tick);
        let envelope = json!({
            "v": PROTOCOL,
            "batch": [{
                "id": id,
                "actor": { "principal": principal.name, "role": principal.role, "player": as_player },
                "action": action,
                "args": args,
                "expires": tick + EXPIRES_TICKS,
            }],
        });
        let command = format!("/fctl {envelope}");
        let reply = match self.link.send(&command).await {
            Ok(reply) => reply,
            // The command may have run; the mod drops the resend as a duplicate if so.
            Err(LinkError::Unavailable(first)) => {
                warn!(id, error = %first, "resending request once");
                self.link.send(&command).await.map_err(|e| ControlError::Unavailable(e.to_string()))?
            }
            Err(e @ LinkError::Config(_)) => return Err(ControlError::Unavailable(e.to_string())),
        };
        parse_reply(id, &reply)
    }

    /// Announce running/paused changes on the stream; heartbeats only say the game is running, so going quiet
    /// has to be noticed by the clock.
    pub async fn watch_running(self: Arc<Self>) {
        let mut was = None;
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let (running, lockdown, game_tick) = self.shared.read(|v| (v.running(now_ms()), v.lockdown, v.tick));
            if was != Some(running) {
                if was.is_some() {
                    info!(running, "game {}", if running { "running" } else { "paused or stopped" });
                }
                was = Some(running);
                self.shared.publish(Update::Status { running, lockdown, tick: game_tick });
            }
        }
    }
}

fn parse_reply(id: &str, reply: &str) -> Result<Ack, ControlError> {
    let unexpected = || ControlError::Unavailable(format!("unexpected reply from the game: {reply:.200}"));
    let reply: Value = serde_json::from_str(reply).map_err(|_| unexpected())?;
    if let Some(error) = reply["error"].as_str() {
        return Err(ControlError::Internal(format!("the mod refused the batch: {error}")));
    }
    let acks: Vec<Ack> = serde_json::from_value(reply["acks"].clone()).map_err(|_| unexpected())?;
    acks.into_iter().find(|a| a.id == id).ok_or_else(unexpected)
}

#[cfg(test)]
pub(crate) mod tests;
