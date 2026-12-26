//! The latest snapshot of every world, shared by all viewers.
//!
//! The ingest thread publishes a world's state after each batch it commits. The snapshot is serialized
//! once and the same bytes go to every live-stream subscriber, so the cost of an update does not grow with
//! the number of viewers, and no viewer causes a database read to learn what changed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use serde::Serialize;
use tokio::sync::broadcast;

use crate::state::WorldState;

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

/// What the API and the live stream send for a world.
#[derive(Debug, Serialize)]
pub struct WorldView<'a> {
    #[serde(flatten)]
    pub state: &'a WorldState,
    pub status: Status,
    pub data_version: String,
    /// Server wall clock (unix ms), for computing ages without trusting the client clock.
    pub now: i64,
}

impl<'a> WorldView<'a> {
    pub fn at(state: &'a WorldState, now: i64) -> Self {
        WorldView { status: status(state, now), data_version: state.data_version(), state, now }
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[derive(Debug)]
pub struct Snapshot {
    pub state: WorldState,
    /// Increases every time the ingest thread commits new data for this world. Responses computed from the
    /// live edge are shared between viewers until it changes.
    pub revision: u64,
    pub status: Status,
    /// The [`WorldView`] as JSON, serialized once for every subscriber.
    pub json: Arc<str>,
}

impl Snapshot {
    fn new(state: WorldState, revision: u64, now: i64) -> Self {
        let view = WorldView::at(&state, now);
        let status = view.status;
        let json = serde_json::to_string(&view).expect("world state serializes").into();
        Snapshot { state, revision, status, json }
    }

    /// The view as of `now`, for a client that is not getting it live (a new subscriber or a plain GET).
    pub fn view(&self, now: i64) -> WorldView<'_> {
        WorldView::at(&self.state, now)
    }
}

/// Result of the ingest thread's latest poll, for `/health`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct IngestHealth {
    /// Unix ms of the last poll that succeeded.
    pub last_ok: Option<i64>,
    /// Set while the most recent poll failed.
    pub error: Option<String>,
    /// Something to fix although records still arrive.
    pub warning: Option<String>,
}

#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

struct Inner {
    worlds: RwLock<HashMap<String, Arc<Snapshot>>>,
    updates: broadcast::Sender<Arc<Snapshot>>,
    ingest: Mutex<IngestHealth>,
}

impl Hub {
    /// `capacity` is how many updates a slow subscriber may fall behind before it skips to the latest.
    pub fn new(worlds: impl IntoIterator<Item = WorldState>, capacity: usize) -> Self {
        let now = now_ms();
        let worlds = worlds.into_iter().map(|s| (s.id.clone(), Arc::new(Snapshot::new(s, 0, now)))).collect();
        let (updates, _) = broadcast::channel(capacity);
        Hub { inner: Arc::new(Inner { worlds: RwLock::new(worlds), updates, ingest: Mutex::default() }) }
    }

    /// Publish a world's state after new data for it was committed.
    pub fn publish(&self, state: WorldState) {
        let now = now_ms();
        let mut worlds = self.inner.worlds.write().unwrap_or_else(PoisonError::into_inner);
        let revision = worlds.get(&state.id).map_or(0, |s| s.revision) + 1;
        self.replace(&mut worlds, Snapshot::new(state, revision, now));
    }

    /// Republish worlds whose status changed only because time passed (running to idle or stale), so
    /// viewers see a server stop without polling.
    pub fn refresh(&self) {
        self.refresh_at(now_ms());
    }

    pub fn refresh_at(&self, now: i64) {
        let mut worlds = self.inner.worlds.write().unwrap_or_else(PoisonError::into_inner);
        let changed: Vec<_> = worlds
            .values()
            .filter(|s| status(&s.state, now) != s.status)
            .map(|s| (s.state.clone(), s.revision))
            .collect();
        for (state, revision) in changed {
            self.replace(&mut worlds, Snapshot::new(state, revision, now));
        }
    }

    /// Store and broadcast under the write lock, so subscribers see updates in the order they were stored.
    fn replace(&self, worlds: &mut HashMap<String, Arc<Snapshot>>, snapshot: Snapshot) {
        let snapshot = Arc::new(snapshot);
        worlds.insert(snapshot.state.id.clone(), snapshot.clone());
        // No receivers is fine: nobody is watching.
        let _ = self.inner.updates.send(snapshot);
    }

    pub fn get(&self, id: &str) -> Option<Arc<Snapshot>> {
        self.inner.worlds.read().unwrap_or_else(PoisonError::into_inner).get(id).cloned()
    }

    /// Every world, or just `id`.
    pub fn matching(&self, id: Option<&str>) -> Vec<Arc<Snapshot>> {
        let worlds = self.inner.worlds.read().unwrap_or_else(PoisonError::into_inner);
        match id {
            Some(id) => worlds.get(id).cloned().into_iter().collect(),
            None => worlds.values().cloned().collect(),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Snapshot>> {
        self.inner.updates.subscribe()
    }

    pub fn subscribers(&self) -> usize {
        self.inner.updates.receiver_count()
    }

    pub fn ingest_ok(&self, warning: Option<String>) {
        *self.inner.ingest.lock().unwrap_or_else(PoisonError::into_inner) =
            IngestHealth { last_ok: Some(now_ms()), error: None, warning };
    }

    pub fn ingest_failed(&self, error: String) {
        self.inner.ingest.lock().unwrap_or_else(PoisonError::into_inner).error = Some(error);
    }

    pub fn ingest_health(&self) -> IngestHealth {
        self.inner.ingest.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}
