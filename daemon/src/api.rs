//! HTTP API and live stream.
//!
//! Series responses for finished time ranges are immutable for a given data version (see
//! [`WorldState::data_version`]): clients pass `v=<version>` and get `Cache-Control: immutable`, so the
//! browser cache holds long-term history and only the live edge is ever refetched.
//!
//! Many viewers cost little more than one: world updates are serialized once and broadcast (see [`hub`]),
//! and live-edge queries are computed once per update and shared (see [`cache`]).

mod cache;
mod hub;
mod pool;

use std::convert::Infallible;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use anyhow::Context;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{Stream, StreamExt, stream};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;
use tower_http::compression::CompressionLayer;
use tower_http::services::{ServeDir, ServeFile};

pub use hub::{Hub, IngestHealth, Snapshot, Status, WorldView, status};

use crate::fine::{self, FineStore};
use crate::planets::Planets;
use crate::query::{self, Selection};
use crate::state::WorldState;
use crate::tiers::Tier;
use cache::LiveCache;
use pool::ReadPool;

/// How many world updates a slow live-stream client may fall behind before it skips to the latest state.
const STREAM_BACKLOG: usize = 256;
/// How often to check whether a world's status changed only because time passed.
const STATUS_REFRESH: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    pool: Arc<ReadPool>,
    hub: Hub,
    fine: Arc<RwLock<FineStore>>,
    series: LiveCache<Arc<SeriesResult>>,
    rates: LiveCache<Bytes>,
}

impl AppState {
    /// Open `readers` read connections and load every known world. `fine` is the ingest thread's
    /// [`crate::ingest::Ingestor::fine`].
    pub fn open(db: &FsPath, readers: usize, fine: Arc<RwLock<FineStore>>) -> anyhow::Result<Self> {
        let worlds = query::worlds(&crate::db::open_reader(db)?).context("loading worlds")?;
        let pool = Arc::new(ReadPool::open(db, readers)?);
        let hub = Hub::new(worlds, STREAM_BACKLOG);
        let (series, rates) = (LiveCache::default(), LiveCache::default());
        Ok(AppState { inner: Arc::new(Inner { pool, hub, fine, series, rates }) })
    }

    fn fine<T>(&self, f: impl FnOnce(&FineStore) -> T) -> T {
        f(&self.inner.fine.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Where the ingest thread publishes world updates.
    pub fn hub(&self) -> &Hub {
        &self.inner.hub
    }

    /// Run a read query on the blocking pool.
    async fn read<T, F>(&self, f: F) -> Result<T, ApiError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> anyhow::Result<T> + Send + 'static,
    {
        self.inner.pool.read(f).await.map_err(|e| ApiError::Internal(format!("{e:#}")))
    }

    fn world(&self, id: &str) -> Result<Arc<Snapshot>, ApiError> {
        self.inner.hub.get(id).ok_or(ApiError::NotFound)
    }
}

/// Republish worlds whose status changed with time. Runs until the process exits.
pub async fn refresh_statuses(hub: Hub) {
    let mut ticks = tokio::time::interval(STATUS_REFRESH);
    loop {
        ticks.tick().await;
        hub.refresh();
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

pub fn router(state: AppState, planets: Arc<Planets>, web_dir: Option<PathBuf>) -> Router {
    let planets = Router::new()
        .route("/api/planets", get(list_planets))
        .route("/api/planets/{name}", get(get_planet))
        .with_state(planets);
    let api = Router::new()
        .route("/health", get(health))
        .route("/api/worlds", get(list_worlds))
        .route("/api/worlds/{id}", get(get_world))
        .route("/api/worlds/{id}/series", get(get_series))
        .route("/api/worlds/{id}/rates", get(get_rates))
        .route("/api/worlds/{id}/catalog", get(get_catalog))
        .route("/api/worlds/{id}/events", get(get_events))
        .route("/api/worlds/{id}/evolution", get(get_evolution))
        .route("/api/stream", get(stream_updates))
        .with_state(state)
        .merge(planets);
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

/// Vite puts content hashes in every file name under /assets, so those never change. Everything else (the
/// page itself) must be revalidated so a new build is picked up.
async fn static_cache_headers(uri: Uri, mut response: Response) -> Response {
    if response.status().is_success() {
        let value = if uri.path().starts_with("/assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    }
    response
}

/// Planets the dashboard has pictures for (see [`crate::planets`]).
async fn list_planets(State(planets): State<Arc<Planets>>) -> Response {
    let mut response = Json(planets.names()).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

async fn get_planet(State(planets): State<Arc<Planets>>, Path(name): Path<String>) -> Result<Response, ApiError> {
    let png = tokio::task::spawn_blocking(move || planets.png(&name))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(format!("{e:#}")))?
        .ok_or(ApiError::NotFound)?;
    let headers = [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "public, max-age=86400")];
    Ok((headers, png).into_response())
}

#[derive(Debug, Serialize)]
struct Health {
    worlds: usize,
    /// Open live streams.
    viewers: usize,
    ingest: IngestHealth,
}

/// 200 while the ingest thread's latest poll succeeded (or none has run yet), 503 while it is failing.
async fn health(State(app): State<AppState>) -> Response {
    let hub = app.hub();
    let health = Health { worlds: hub.matching(None).len(), viewers: hub.subscribers(), ingest: hub.ingest_health() };
    let code = if health.ingest.error.is_some() { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::OK };
    (code, Json(health)).into_response()
}

async fn list_worlds(State(app): State<AppState>) -> Json<Vec<serde_json::Value>> {
    let now = hub::now_ms();
    let mut worlds = app.hub().matching(None);
    worlds.sort_by(|a, b| b.state.last_seen.cmp(&a.state.last_seen).then_with(|| a.state.id.cmp(&b.state.id)));
    Json(worlds.iter().map(|s| serde_json::to_value(s.view(now)).expect("world state serializes")).collect())
}

async fn get_world(State(app): State<AppState>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let world = app.world(&id)?;
    Ok(Json(world.view(hub::now_ms())).into_response())
}

/// Read a world's stored state and run `f` in one read transaction, so the data and the state that
/// describes it (version, last tick) are from the same moment.
fn with_state<T>(c: &Connection, id: &str, f: impl FnOnce(&WorldState) -> anyhow::Result<T>) -> anyhow::Result<T> {
    let tx = c.unchecked_transaction()?;
    let state = query::world(&tx, id)?.with_context(|| format!("world {id} vanished"))?;
    f(&state)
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
    res: &'static str,
    res_ticks: u64,
    data_version: String,
    /// `[bucket start tick, input, output]`, amounts per bucket.
    points: Vec<query::Point>,
}

/// A computed series response and the state it was computed against.
#[derive(Debug)]
struct SeriesResult {
    version: String,
    last_tick: u64,
    settled_tick: u64,
    /// The requested end, resolved against `last_tick` when open.
    to: u64,
    body: Bytes,
}

fn series_etag(version: &str, last_tick: u64, res_ticks: u64) -> String {
    format!("\"{version}-{last_tick}-{res_ticks}\"")
}

/// Series resolutions: one second from memory (the last ten minutes only), or a stored tier.
#[derive(Debug, Clone, Copy)]
enum Res {
    Fine,
    Stored(Tier),
}

impl Res {
    fn parse(s: Option<&str>) -> Result<Res, ApiError> {
        match s {
            None => Ok(Res::Stored(Tier::M1)),
            Some("1s") => Ok(Res::Fine),
            Some(r) => Tier::parse(r)
                .map(Res::Stored)
                .ok_or_else(|| ApiError::BadRequest(format!("res must be 1s, 1m, 10m or 1h, not {r}"))),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Res::Fine => "1s",
            Res::Stored(t) => t.name(),
        }
    }

    fn ticks(self) -> u64 {
        match self {
            Res::Fine => fine::TICKS,
            Res::Stored(t) => t.ticks(),
        }
    }
}

async fn get_series(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<SeriesParams>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let res = Res::parse(p.res.as_deref())?;
    let from = p.from.unwrap_or(0);
    if p.to.is_some_and(|to| from > to) {
        return Err(ApiError::BadRequest("from is after to".into()));
    }
    let world = app.world(&id)?;
    let if_none_match = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok());
    // A client polling the live edge that already has the latest data: answer without touching the database.
    if if_none_match == Some(series_etag(&world.state.data_version(), world.state.last_tick, res.ticks()).as_str()) {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    let key = format!("{}|{}|{:?}|{:?}|{res:?}|{from}|{:?}", p.kind, p.name, p.quality, p.surface, p.to);
    let tier = match res {
        Res::Stored(tier) => tier,
        Res::Fine => {
            // From memory, and always the live edge: never immutable.
            let state = &world.state;
            let to = p.to.unwrap_or(state.last_tick);
            let selection = Selection {
                kind: &p.kind,
                name: &p.name,
                quality: p.quality.as_deref(),
                surface: p.surface.as_deref(),
            };
            let points = app.fine(|f| f.series(&id, &selection, from, to));
            let version = state.data_version();
            let etag = series_etag(&version, state.last_tick, res.ticks());
            let body = SeriesResponse { res: res.name(), res_ticks: res.ticks(), data_version: version, points };
            let mut response = Json(body).into_response();
            response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            response.headers_mut().insert(header::ETAG, HeaderValue::from_str(&etag).expect("ascii"));
            return Ok(response);
        }
    };
    let to_param = p.to;
    let result = app
        .inner
        .series
        .get_or_try_init(&id, world.revision, key, || {
            let id = id.clone();
            let (kind, name, quality, surface) = (p.kind.clone(), p.name.clone(), p.quality.clone(), p.surface.clone());
            app.read(move |c| {
                with_state(c, &id, |state| {
                    let to = to_param.unwrap_or(state.last_tick);
                    let q = Selection {
                        kind: &kind,
                        name: &name,
                        quality: quality.as_deref(),
                        surface: surface.as_deref(),
                    };
                    let points = query::series(c, &id, &q, tier, from, to)?;
                    let version = state.data_version();
                    let response = SeriesResponse {
                        res: tier.name(),
                        res_ticks: tier.ticks(),
                        data_version: version.clone(),
                        points,
                    };
                    Ok(Arc::new(SeriesResult {
                        version,
                        last_tick: state.last_tick,
                        settled_tick: state.settled_tick(),
                        to,
                        body: serde_json::to_vec(&response)?.into(),
                    }))
                })
            })
        })
        .await?;
    // Final when every requested bucket ends before the settled point and the client asked for this version.
    let immutable = p.v.as_deref() == Some(result.version.as_str())
        && (result.to / tier.ticks() + 1) * tier.ticks() <= result.settled_tick;
    let mut response = json_bytes(result.body.clone());
    let cache = if immutable { "public, max-age=31536000, immutable" } else { "no-cache" };
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if !immutable {
        let etag = series_etag(&result.version, result.last_tick, tier.ticks());
        response.headers_mut().insert(header::ETAG, HeaderValue::from_str(&etag).expect("ascii"));
    }
    Ok(response)
}

fn json_bytes(body: Bytes) -> Response {
    ([(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))], body).into_response()
}

#[derive(Debug, Deserialize)]
pub struct RatesParams {
    kind: Option<String>,
    surface: Option<String>,
    /// Window: 5s, 1m, 10m, 1h, 10h or 50h of game time.
    window: Option<String>,
    limit: Option<usize>,
}

async fn get_rates(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<RatesParams>,
) -> Result<Response, ApiError> {
    let (res, buckets) = match p.window.as_deref().unwrap_or("10m") {
        "5s" => (Res::Fine, 5),
        "1m" => (Res::Fine, 60),
        "10m" => (Res::Stored(Tier::M1), 10),
        "1h" => (Res::Stored(Tier::M1), 60),
        "10h" => (Res::Stored(Tier::M10), 60),
        "50h" => (Res::Stored(Tier::H1), 50),
        w => return Err(ApiError::BadRequest(format!("window must be 5s, 1m, 10m, 1h, 10h or 50h, not {w}"))),
    };
    let world = app.world(&id)?;
    let kind = p.kind.unwrap_or_else(|| "item".into());
    let limit = p.limit.unwrap_or(50);
    let tier = match res {
        Res::Stored(tier) => tier,
        Res::Fine => {
            let mut rates = app.fine(|f| f.rates(&id, world.state.last_tick, &kind, buckets, p.surface.as_deref()));
            rates.truncate(limit);
            return Ok(Json(rates).into_response());
        }
    };
    let key = format!("{kind}|{:?}|{tier:?}|{buckets}|{limit}", p.surface);
    let body = app
        .inner
        .rates
        .get_or_try_init(&id, world.revision, key, || {
            let id = id.clone();
            app.read(move |c| {
                with_state(c, &id, |state| {
                    let mut rates = query::rates(c, state, &kind, tier, buckets, p.surface.as_deref())?;
                    rates.truncate(limit);
                    Ok(Bytes::from(serde_json::to_vec(&rates)?))
                })
            })
        })
        .await?;
    Ok(json_bytes(body))
}

async fn get_catalog(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<query::CatalogEntry>>, ApiError> {
    app.world(&id)?;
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
    app.world(&id)?;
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
    let span = to.min(app.world(&id)?.state.last_tick).saturating_sub(from);
    let step = (span / points).max(1);
    Ok(Json(app.read(move |c| query::evolution(c, &id, &p.surface, from, to, step)).await?))
}

#[derive(Debug, Deserialize)]
pub struct StreamParams {
    world: Option<String>,
}

fn world_event(json: &str) -> Result<Event, Infallible> {
    Ok(Event::default().event("world").data(json))
}

/// Server-sent events: a `world` event with the full [`WorldView`] immediately, then on every change. Every
/// subscriber gets the same serialized update; one that falls too far behind skips to the current state.
async fn stream_updates(
    State(app): State<AppState>,
    Query(p): Query<StreamParams>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // Subscribe before reading the current state so nothing published in between is missed.
    let updates = BroadcastStream::new(app.hub().subscribe());
    let filter = p.world;
    let now = hub::now_ms();
    let initial: Vec<_> = app
        .hub()
        .matching(filter.as_deref())
        .iter()
        .map(|s| world_event(&serde_json::to_string(&s.view(now)).expect("world state serializes")))
        .collect();
    let hub = app.hub().clone();
    let changes = updates.flat_map(move |msg| {
        let events: Vec<_> = match msg {
            Ok(s) if filter.as_ref().is_none_or(|f| *f == s.state.id) => vec![world_event(&s.json)],
            Ok(_) => Vec::new(),
            Err(BroadcastStreamRecvError::Lagged(_)) => {
                hub.matching(filter.as_deref()).iter().map(|s| world_event(&s.json)).collect()
            }
        };
        stream::iter(events)
    });
    Sse::new(stream::iter(initial).chain(changes)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

#[cfg(test)]
mod tests;
