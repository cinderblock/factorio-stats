//! `/api/control/*`: the web's way into the game. Every route needs `Authorization: Bearer <token>` (see
//! `factorio-stats control token create`). docs/control-protocol.md describes the routes.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::{Stream, StreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

use super::auth::{self, Principal, Role, now_ms};
use super::db;
use super::link::GameLink;
use super::schema;
use super::service::{AckStatus, Control, ControlError, Submit};
use super::view::{GameView, Update};

pub fn router<L: GameLink + 'static>(control: Arc<Control<L>>) -> Router {
    Router::new()
        .route("/api/control/status", get(status::<L>))
        .route("/api/control/actions", get(actions::<L>))
        .route("/api/control/actions/{name}", post(submit::<L>))
        .route("/api/control/channels", get(channels::<L>))
        .route("/api/control/channels/{name}", get(channel::<L>))
        .route("/api/control/channels/{name}/outputs", put(set_outputs::<L>))
        .route("/api/control/requests/{id}", get(request::<L>))
        .route("/api/control/stream", get(stream_updates::<L>))
        .with_state(control)
}

pub struct ApiError(ControlError);

impl From<ControlError> for ApiError {
    fn from(e: ControlError) -> Self {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let e = self.0;
        let status = match &e {
            ControlError::NotFound(_) => StatusCode::NOT_FOUND,
            ControlError::Forbidden { .. } => StatusCode::FORBIDDEN,
            ControlError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ControlError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            ControlError::Paused(_) | ControlError::NoGame => StatusCode::SERVICE_UNAVAILABLE,
            ControlError::Unavailable(_) => StatusCode::BAD_GATEWAY,
            ControlError::Internal(m) => {
                tracing::error!(error = %m, "control request failed");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "code": "internal", "error": "internal error" })),
                )
                    .into_response();
            }
        };
        let mut res = (status, Json(json!({ "code": e.code(), "error": e.to_string() }))).into_response();
        if let ControlError::RateLimited(wait) = e {
            let secs = wait.as_secs_f64().ceil().max(1.0) as u64;
            res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        res
    }
}

fn unauthorized() -> Response {
    let mut res = (StatusCode::UNAUTHORIZED, Json(json!({ "code": "unauthorized", "error": "bearer token required" })))
        .into_response();
    res.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    res
}

/// The authenticated caller and where they connected from.
pub struct Caller {
    pub principal: Principal,
    pub client: Option<String>,
}

impl<L: GameLink + 'static> FromRequestParts<Arc<Control<L>>> for Caller {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, control: &Arc<Control<L>>) -> Result<Self, Response> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|t| t.trim().to_owned())
            .ok_or_else(unauthorized)?;
        let principal = control
            .with_db(move |c| auth::authenticate(c, &token))
            .await
            .map_err(|e| ApiError(e).into_response())?
            .ok_or_else(unauthorized)?;
        let client = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|ci| ci.0.ip().to_string());
        Ok(Caller { principal, client })
    }
}

async fn status<L: GameLink + 'static>(State(c): State<Arc<Control<L>>>, caller: Caller) -> Json<Value> {
    let view = c.shared.snapshot();
    Json(json!({
        "world": view.world,
        "tick": view.tick,
        "running": view.running(now_ms()),
        "players_online": view.players_online,
        "lockdown": view.lockdown,
        "registry_errors": view.registry_errors,
        "principal": caller.principal,
        "linked_players": view.links.iter().filter(|(p, _)| *p == caller.principal.name).map(|(_, pl)| pl).collect::<Vec<_>>(),
    }))
}

/// Every registered action, with an argument schema and whether this caller may call it.
async fn actions<L: GameLink + 'static>(State(c): State<Arc<Control<L>>>, caller: Caller) -> Json<Value> {
    let p = &caller.principal;
    let list: Vec<Value> = c.shared.read(|view| {
        view.actions
            .iter()
            .map(|(name, def)| {
                json!({
                    "name": name,
                    "description": def.description,
                    "role": def.role,
                    "as_player": def.as_player,
                    "rate": def.rate,
                    "args": schema::args_schema(&def.params),
                    "allowed": p.role >= def.role && p.may_call(name),
                })
            })
            .collect()
    });
    Json(Value::Array(list))
}

/// Bad bodies get the same JSON errors as everything else.
fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    body.map(|Json(b)| b).map_err(|e| ApiError(ControlError::BadRequest(e.body_text())))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Outputs {
    signals: Value,
}

async fn submit<L: GameLink + 'static>(
    State(c): State<Arc<Control<L>>>,
    caller: Caller,
    Path(name): Path<String>,
    body: Result<Json<Submit>, JsonRejection>,
) -> Result<Response, ApiError> {
    ack_response(&c, &caller, &name, json_body(body)?).await
}

async fn set_outputs<L: GameLink + 'static>(
    State(c): State<Arc<Control<L>>>,
    caller: Caller,
    Path(name): Path<String>,
    body: Result<Json<Outputs>, JsonRejection>,
) -> Result<Response, ApiError> {
    let body = json_body(body)?;
    let submit = Submit { args: Some(json!({ "channel": name, "signals": body.signals })), as_player: None };
    ack_response(&c, &caller, "fctl.signals.set", submit).await
}

/// 200 when it ran, 202 when the result comes later (on the stream), 422 when the mod refused or it failed.
async fn ack_response<L: GameLink + 'static>(
    c: &Control<L>,
    caller: &Caller,
    action: &str,
    submit: Submit,
) -> Result<Response, ApiError> {
    let ack = c.submit(&caller.principal, caller.client.as_deref(), action, submit).await?;
    let status = match ack.status {
        AckStatus::Done => StatusCode::OK,
        AckStatus::Queued | AckStatus::Duplicate => StatusCode::ACCEPTED,
        AckStatus::Rejected | AckStatus::Failed => StatusCode::UNPROCESSABLE_ENTITY,
    };
    Ok((status, Json(ack)).into_response())
}

fn may_read_channel(view: &GameView, role: Role, name: &str) -> bool {
    view.channels.get(name).is_none_or(|ch| role >= ch.read_role)
}

fn channel_json(view: &GameView, name: &str) -> Value {
    match view.channels.get(name) {
        Some(ch) => json!({
            "name": name,
            "inputs": ch.inputs.values().collect::<Vec<_>>(),
            "outputs": ch.outputs,
            "read_role": ch.read_role,
            "write_role": ch.write_role,
        }),
        None => {
            json!({ "name": name, "inputs": [], "outputs": [], "read_role": Role::Observe, "write_role": Role::Interact })
        }
    }
}

async fn channels<L: GameLink + 'static>(State(c): State<Arc<Control<L>>>, caller: Caller) -> Json<Value> {
    let role = caller.principal.role;
    Json(c.shared.read(|view| {
        Value::Array(
            view.channels
                .keys()
                .filter(|name| may_read_channel(view, role, name))
                .map(|name| channel_json(view, name))
                .collect(),
        )
    }))
}

async fn channel<L: GameLink + 'static>(
    State(c): State<Arc<Control<L>>>,
    caller: Caller,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let role = caller.principal.role;
    c.shared.read(|view| {
        if may_read_channel(view, role, &name) {
            Ok(Json(channel_json(view, &name)))
        } else {
            Err(ApiError(ControlError::Forbidden {
                code: "forbidden",
                message: format!("channel {name} needs role {}", view.channels[&name].read_role.as_str()),
            }))
        }
    })
}

/// A request's audit trail: what was asked, the mod's ack, and its result. Callers see their own; admins all.
async fn request<L: GameLink + 'static>(
    State(c): State<Arc<Control<L>>>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let lookup = id.clone();
    let rows = c.with_db(move |conn| db::audit_rows(conn, None, Some(&lookup), 100)).await?;
    let Some(first) = rows.last() else { return Err(ControlError::NotFound(format!("no request {id}")).into()) };
    if caller.principal.role < Role::Admin && first.principal != caller.principal.name {
        return Err(ControlError::NotFound(format!("no request {id}")).into());
    }
    let result = rows.iter().find(|r| r.kind == "result").map(|r| &r.detail);
    Ok(Json(json!({
        "id": id,
        "principal": first.principal,
        "action": first.action,
        "result": result,
        "trail": rows.iter().rev().map(|r| json!({ "at_ms": r.at_ms, "kind": r.kind, "detail": r.detail })).collect::<Vec<_>>(),
    })))
}

/// Whether `principal` may see `update`.
fn visible(view: &GameView, principal: &Principal, update: &Update) -> bool {
    match update {
        Update::Result { principal: owner, .. } => principal.role >= Role::Admin || *owner == principal.name,
        Update::Signals { channel, .. } | Update::Outputs { channel, .. } => {
            may_read_channel(view, principal.role, channel)
        }
        // Topics are declared by mods; anything undeclared is for admins.
        Update::Event { topic, .. } => principal.role >= view.events.get(topic).map_or(Role::Admin, |e| e.role),
        Update::Status { .. } => true,
    }
}

fn event(update: &Update) -> Event {
    let name = match update {
        Update::Result { .. } => "result",
        Update::Signals { .. } => "signals",
        Update::Outputs { .. } => "outputs",
        Update::Event { .. } => "event",
        Update::Status { .. } => "status",
    };
    Event::default().event(name).json_data(update).unwrap_or_default()
}

/// Server-sent events: a `status` event first, then results of this caller's requests, channel changes and
/// mod events it may read. A `lagged` event means some were missed: refetch status and channels.
async fn stream_updates<L: GameLink + 'static>(
    State(c): State<Arc<Control<L>>>,
    caller: Caller,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let updates = BroadcastStream::new(c.shared.updates.subscribe());
    let initial =
        c.shared.read(|v| Update::Status { running: v.running(now_ms()), lockdown: v.lockdown, tick: v.tick });
    let principal = caller.principal;
    let shared = c.shared.clone();
    let changes = updates.filter_map(move |msg| {
        let out = match msg {
            Ok(update) => shared.read(|v| visible(v, &principal, &update)).then(|| event(&update)),
            Err(BroadcastStreamRecvError::Lagged(n)) => Some(Event::default().event("lagged").data(n.to_string())),
        };
        std::future::ready(out.map(Ok))
    });
    let events = stream::iter([Ok(event(&initial))]).chain(changes);
    Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

#[cfg(test)]
mod tests;
