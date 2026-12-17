//! HTTP API and live stream.
//!
//! Series responses for finished time ranges are immutable for a given data version (see
//! [`WorldState::data_version`]): clients pass `v=<version>` and get `Cache-Control: immutable`, so the
//! browser cache holds long-term history and only the live edge is ever refetched.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use futures_util::{Stream, StreamExt, stream};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tower_http::compression::CompressionLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::query::{self, SeriesQuery};
use crate::state::WorldState;
use crate::tiers::Tier;

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    reader: Mutex<Connection>,
    updates: broadcast::Sender<String>,
}

impl AppState {
    pub fn new(reader: Connection, updates: broadcast::Sender<String>) -> Self {
        AppState { inner: Arc::new(Inner { reader: Mutex::new(reader), updates }) }
    }

    /// Run a read query on the blocking pool.
    async fn read<T, F>(&self, f: F) -> Result<T, ApiError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> anyhow::Result<T> + Send + 'static,
    {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            let conn = inner.reader.lock().unwrap_or_else(|e| e.into_inner());
            f(&conn)
        })
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(format!("{e:#}")))
    }

    async fn world(&self, id: String) -> Result<WorldState, ApiError> {
        self.read(move |c| query::world(c, &id)).await?.ok_or(ApiError::NotFound)
    }
}

#[derive(Debug)]
pub enum ApiError {
    NotFound,
    BadRequest(String),
    Internal(String),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            ApiError::NotFound => (StatusCode::NOT_FOUND, "not found".to_owned()),
            ApiError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
            ApiError::Internal(m) => {
                tracing::error!(error = %m, "request failed");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal error".to_owned())
            }
        };
        (status, Json(serde_json::json!({ "error": message }))).into_response()
    }
}

/// Whether the game is writing right now, judged from when its records last arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Records are arriving on schedule.
    Running,
    /// Nothing recent and nobody online: the server is auto-paused or stopped while empty.
    Idle,
    /// Nothing recent although players were online: the server or the daemon's view of it is down.
    Stale,
    /// Only backlog has been read so far.
    Unknown,
}

pub fn status(state: &WorldState, now_ms: i64) -> Status {
    let Some(seen) = state.last_seen else { return Status::Unknown };
    let speed = if state.speed > 0.0 { state.speed } else { 1.0 };
    let interval_ms = state.interval() as f64 * 1000.0 / 60.0 / speed;
    if (now_ms - seen) as f64 <= 2.0 * interval_ms + 15_000.0 {
        Status::Running
    } else if state.players_online == 0 {
        Status::Idle
    } else {
        Status::Stale
    }
}

#[derive(Debug, Serialize)]
pub struct WorldView {
    #[serde(flatten)]
    pub state: WorldState,
    pub status: Status,
    pub data_version: String,
    /// Server wall clock (unix ms), for computing ages without trusting the client clock.
    pub now: i64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn view(state: WorldState) -> WorldView {
    let now = now_ms();
    WorldView { status: status(&state, now), data_version: state.data_version(), state, now }
}

pub fn router(state: AppState, web_dir: Option<PathBuf>) -> Router {
    let api = Router::new()
        .route("/api/worlds", get(list_worlds))
        .route("/api/worlds/{id}", get(get_world))
        .route("/api/worlds/{id}/series", get(get_series))
        .route("/api/worlds/{id}/rates", get(get_rates))
        .route("/api/worlds/{id}/catalog", get(get_catalog))
        .route("/api/worlds/{id}/events", get(get_events))
        .route("/api/worlds/{id}/evolution", get(get_evolution))
        .route("/api/stream", get(stream_updates))
        // Unknown API paths answer JSON, not the dashboard page. Routers merged later (control) still win.
        .route("/api/{*rest}", any(api_not_found))
        .with_state(state);
    let app = match web_dir {
        Some(dir) => {
            let index = dir.join("index.html");
            let files = Router::new()
                .fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)))
                .layer(middleware::map_response(static_cache_headers));
            api.merge(files)
        }
        None => api,
    };
    // The default predicate skips text/event-stream, so the live stream is not buffered.
    app.layer(CompressionLayer::new())
}

async fn api_not_found(uri: Uri) -> Response {
    let body = serde_json::json!({ "code": "not_found", "error": format!("no API route {}", uri.path()) });
    (StatusCode::NOT_FOUND, Json(body)).into_response()
}

/// Vite puts content hashes in every file name under /assets, so those never change. Everything else (the
/// page itself) must be revalidated so a new build is picked up.
async fn static_cache_headers(uri: Uri, mut response: Response) -> Response {
    if response.status().is_success() {
        let value = if uri.path().starts_with("/assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    }
    response
}

async fn list_worlds(State(app): State<AppState>) -> Result<Json<Vec<WorldView>>, ApiError> {
    let mut worlds: Vec<WorldView> = app.read(query::worlds).await?.into_iter().map(view).collect();
    worlds.sort_by(|a, b| b.state.last_seen.cmp(&a.state.last_seen).then_with(|| a.state.id.cmp(&b.state.id)));
    Ok(Json(worlds))
}

async fn get_world(State(app): State<AppState>, Path(id): Path<String>) -> Result<Json<WorldView>, ApiError> {
    Ok(Json(view(app.world(id).await?)))
}

#[derive(Debug, Deserialize)]
pub struct SeriesParams {
    kind: String,
    name: String,
    quality: Option<String>,
    surface: Option<String>,
    res: Option<String>,
    from: Option<u64>,
    to: Option<u64>,
    /// The data version the client believes is current; enables immutable caching.
    v: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SeriesResponse {
    res: Tier,
    res_ticks: u64,
    data_version: String,
    /// `[bucket start tick, input, output]`, amounts per bucket.
    points: Vec<query::Point>,
}

async fn get_series(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<SeriesParams>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let tier = match p.res.as_deref() {
        None => Tier::M1,
        Some(r) => Tier::parse(r).ok_or_else(|| ApiError::BadRequest(format!("res must be 1m, 10m or 1h, not {r}")))?,
    };
    let state = app.world(id.clone()).await?;
    let version = state.data_version();
    let to = p.to.unwrap_or(state.last_tick);
    let from = p.from.unwrap_or(0);
    if from > to {
        return Err(ApiError::BadRequest("from is after to".into()));
    }
    let etag = format!("\"{version}-{}-{}\"", state.last_tick, tier.ticks());
    // Final when every requested bucket ends before the settled point and the client asked for this version.
    let immutable =
        p.v.as_deref() == Some(version.as_str()) && (to / tier.ticks() + 1) * tier.ticks() <= state.settled_tick();
    if !immutable && headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    let points = app
        .read(move |c| {
            query::series(
                c,
                &id,
                &SeriesQuery {
                    kind: &p.kind,
                    name: &p.name,
                    quality: p.quality.as_deref(),
                    surface: p.surface.as_deref(),
                    tier,
                    from,
                    to,
                },
            )
        })
        .await?;
    let mut response =
        Json(SeriesResponse { res: tier, res_ticks: tier.ticks(), data_version: version, points }).into_response();
    let cache = if immutable { "public, max-age=31536000, immutable" } else { "no-cache" };
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if !immutable {
        response.headers_mut().insert(header::ETAG, HeaderValue::from_str(&etag).expect("ascii"));
    }
    Ok(response)
}

#[derive(Debug, Deserialize)]
pub struct RatesParams {
    kind: Option<String>,
    surface: Option<String>,
    /// Window: 10m, 1h, 10h or 50h of game time.
    window: Option<String>,
    limit: Option<usize>,
}

async fn get_rates(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<RatesParams>,
) -> Result<Json<Vec<query::Rate>>, ApiError> {
    let (tier, buckets) = match p.window.as_deref().unwrap_or("10m") {
        "10m" => (Tier::M1, 10),
        "1h" => (Tier::M1, 60),
        "10h" => (Tier::M10, 60),
        "50h" => (Tier::H1, 50),
        w => return Err(ApiError::BadRequest(format!("window must be 10m, 1h, 10h or 50h, not {w}"))),
    };
    let state = app.world(id).await?;
    let kind = p.kind.unwrap_or_else(|| "item".into());
    let limit = p.limit.unwrap_or(50);
    let mut rates = app.read(move |c| query::rates(c, &state, &kind, tier, buckets, p.surface.as_deref())).await?;
    rates.truncate(limit);
    Ok(Json(rates))
}

async fn get_catalog(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<query::CatalogEntry>>, ApiError> {
    Ok(Json(app.read(move |c| query::catalog(c, &id)).await?))
}

#[derive(Debug, Deserialize)]
pub struct EventsParams {
    limit: Option<u32>,
    before: Option<u64>,
}

async fn get_events(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<EventsParams>,
) -> Result<Json<Vec<query::Event>>, ApiError> {
    let limit = p.limit.unwrap_or(100).min(1000);
    Ok(Json(app.read(move |c| query::events(c, &id, limit, p.before)).await?))
}

#[derive(Debug, Deserialize)]
pub struct EvolutionParams {
    surface: String,
    from: Option<u64>,
    to: Option<u64>,
    /// Maximum number of points; history is thinned to fit.
    points: Option<u64>,
}

async fn get_evolution(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<EvolutionParams>,
) -> Result<Json<Vec<query::EvolutionPoint>>, ApiError> {
    let from = p.from.unwrap_or(0);
    let to = p.to.unwrap_or(u64::MAX / 2);
    let points = p.points.unwrap_or(500).clamp(10, 5000);
    let state = app.world(id.clone()).await?;
    let span = to.min(state.last_tick).saturating_sub(from);
    let step = (span / points).max(1);
    Ok(Json(app.read(move |c| query::evolution(c, &id, &p.surface, from, to, step)).await?))
}

#[derive(Debug, Deserialize)]
pub struct StreamParams {
    world: Option<String>,
}

/// Server-sent events: a `world` event with the full [`WorldView`] immediately, then on every change.
async fn stream_updates(
    State(app): State<AppState>,
    Query(p): Query<StreamParams>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let filter = p.world;
    let updates = BroadcastStream::new(app.inner.updates.subscribe());
    let initial: Vec<String> = match &filter {
        Some(id) => vec![id.clone()],
        None => app.read(query::worlds).await.map(|w| w.into_iter().map(|s| s.id).collect()).unwrap_or_default(),
    };
    let changes = updates.filter_map(move |msg| {
        let filter = filter.clone();
        async move {
            match msg {
                Ok(id) if filter.as_ref().is_none_or(|f| *f == id) => Some(id),
                Ok(_) => None,
                // Lagged: the client missed some notifications; the next one carries the full state anyway.
                Err(_) => None,
            }
        }
    });
    let events = stream::iter(initial).chain(changes).then(move |id| {
        let app = app.clone();
        async move {
            let event = match app.world(id).await {
                Ok(state) => Event::default().event("world").json_data(view(state)).unwrap_or_default(),
                Err(_) => Event::default().comment("world unavailable"),
            };
            Ok(event)
        }
    });
    Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

#[cfg(test)]
mod tests;
