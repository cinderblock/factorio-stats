//! The latest known state of one world: everything the dashboard shows that is not a time series.
//! Built by folding records in order, persisted as JSON alongside the series data.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::protocol::{Evolution, PlayerEvent, PlayerSnapshot, Record, Session, Surface};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldState {
    pub id: String,
    /// Increases every time the game is seen going back in time (a server reloaded an older save). Data
    /// after the rollback point is discarded, so cached series from an older epoch are invalid.
    pub epoch: u32,
    /// Tick of the first session this daemon saw. Backfilled history only fills time before this.
    pub live_start: Option<u64>,
    pub session: Option<Session>,
    pub last_tick: u64,
    pub ticks_played: u64,
    pub speed: f64,
    pub paused: bool,
    pub players_online: u32,
    pub rockets_launched: u64,
    /// Wall-clock time (unix ms) a record was last read while the game was writing live.
    pub last_seen: Option<i64>,
    pub players: BTreeMap<String, Player>,
    pub surfaces: Vec<Surface>,
    pub evolution: BTreeMap<String, Evolution>,
    pub research: Option<Research>,
    pub backfill: Option<BackfillStatus>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Player {
    pub index: u32,
    pub online: bool,
    pub admin: bool,
    /// Total online ticks as of `snapshot_tick`. For online players add `last_tick - snapshot_tick`.
    pub online_time: u64,
    pub snapshot_tick: u64,
    pub last_online: u64,
    /// Tick the current (or last) session started, if a join was seen.
    pub joined_tick: Option<u64>,
    /// Length in ticks of the last completed session, if both its join and leave were seen.
    pub last_session_ticks: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Research {
    pub current: Option<String>,
    pub progress: Option<f64>,
    pub queue: Vec<String>,
    pub researched: u32,
    pub total: u32,
    pub last_finished: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BackfillStatus {
    pub id: u32,
    pub steps: u32,
    pub records: u64,
    pub done: bool,
}

impl WorldState {
    pub fn new(id: &str) -> Self {
        WorldState { id: id.to_owned(), speed: 1.0, ..Default::default() }
    }

    /// Changes whenever already-stored history changes (a rollback or a new backfill run). Series responses
    /// for finished time ranges are immutable within one version.
    pub fn data_version(&self) -> String {
        format!("{}.{}", self.epoch, self.backfill.as_ref().map_or(0, |b| b.id))
    }

    /// Collection interval in ticks.
    pub fn interval(&self) -> u64 {
        self.session.as_ref().map_or(crate::ingest::DEFAULT_INTERVAL, |s| s.interval)
    }

    /// Ticks before which every bucket is final: no later record can add to it.
    pub fn settled_tick(&self) -> u64 {
        self.last_tick.saturating_sub(self.interval())
    }

    /// Fold one record into the state. Series data is handled by the store; this only tracks "now".
    pub fn apply(&mut self, record: &Record) {
        if let Some(tick) = record.tick() {
            self.last_tick = self.last_tick.max(tick);
        }
        match record {
            Record::Session(s) => {
                self.live_start.get_or_insert(s.tick);
                self.ticks_played = s.ticks_played;
                self.speed = s.speed;
                self.session = Some(s.clone());
            }
            Record::Players { tick, players } => self.apply_players(*tick, players),
            Record::Player { tick, event, name: Some(name), .. } => {
                let p = self.players.entry(name.clone()).or_default();
                match event {
                    PlayerEvent::Joined => {
                        p.online = true;
                        p.joined_tick = Some(*tick);
                    }
                    PlayerEvent::Left => {
                        p.online = false;
                        p.last_online = *tick;
                        if let Some(joined) = p.joined_tick {
                            p.last_session_ticks = Some(tick.saturating_sub(joined));
                        }
                    }
                }
                self.players_online = self.players.values().filter(|p| p.online).count() as u32;
            }
            Record::Surfaces { surfaces, .. } => self.surfaces = surfaces.clone(),
            Record::Heartbeat { ticks_played, speed, paused, players_online, rockets_launched, .. } => {
                self.ticks_played = *ticks_played;
                self.speed = *speed;
                self.paused = *paused;
                self.players_online = *players_online;
                self.rockets_launched = *rockets_launched;
            }
            Record::Evolution { surfaces, .. } => self.evolution = surfaces.clone(),
            Record::Research { current, progress, queue, researched, total, .. } => {
                let last_finished = self.research.take().and_then(|r| r.last_finished);
                self.research = Some(Research {
                    current: current.clone(),
                    progress: *progress,
                    queue: queue.clone(),
                    researched: *researched,
                    total: *total,
                    last_finished,
                });
            }
            Record::ResearchFinished { name, .. } => {
                self.research.get_or_insert_with(Default::default).last_finished = Some(name.clone());
            }
            Record::BackfillStart { id, steps, .. } => {
                self.backfill = Some(BackfillStatus { id: *id, steps: *steps, records: 0, done: false });
            }
            Record::Backfill(b) => {
                if let Some(s) = self.backfill.as_mut().filter(|s| s.id == b.id) {
                    s.records += 1;
                }
            }
            Record::BackfillDone { id, .. } => {
                if let Some(s) = self.backfill.as_mut().filter(|s| s.id == *id) {
                    s.done = true;
                }
            }
            _ => {}
        }
    }

    fn apply_players(&mut self, tick: u64, players: &[PlayerSnapshot]) {
        for snap in players {
            let p = self.players.entry(snap.name.clone()).or_default();
            if snap.online && !p.online && p.joined_tick.is_none() {
                // Online at session start without a join event (e.g. the host in single player).
                p.joined_tick = Some(tick);
            }
            p.index = snap.index;
            p.online = snap.online;
            p.admin = snap.admin;
            p.online_time = snap.online_time;
            p.snapshot_tick = tick;
            p.last_online = snap.last_online;
        }
        self.players_online = self.players.values().filter(|p| p.online).count() as u32;
    }

    /// Forget everything after `tick`, the point a rollback returned to.
    pub fn rewind(&mut self, tick: u64) {
        self.epoch += 1;
        self.last_tick = tick;
        for p in self.players.values_mut() {
            // Whoever is on after the reload will be reported by the new session's players record.
            p.online = false;
            if p.joined_tick.is_some_and(|j| j > tick) {
                p.joined_tick = None;
            }
        }
        self.players_online = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::parse;

    fn apply(state: &mut WorldState, line: &str) {
        state.apply(&parse(line).unwrap());
    }

    #[test]
    fn tracks_player_sessions() {
        let mut s = WorldState::new("w");
        apply(&mut s, r#"{"type":"player","event":"joined","name":"cam","tick":100}"#);
        assert!(s.players["cam"].online);
        assert_eq!(s.players_online, 1);
        apply(&mut s, r#"{"type":"player","event":"left","name":"cam","tick":700,"reason":"quit"}"#);
        let p = &s.players["cam"];
        assert!(!p.online);
        assert_eq!(p.last_session_ticks, Some(600));
        assert_eq!(p.last_online, 700);
        assert_eq!(s.players_online, 0);
        assert_eq!(s.last_tick, 700);
    }

    #[test]
    fn players_snapshot_updates_totals() {
        let mut s = WorldState::new("w");
        apply(
            &mut s,
            r#"{"type":"players","tick":50,"players":[{"name":"a","index":1,"online":true,"online_time":40,"last_online":50,"admin":true},{"name":"b","index":2,"online":false,"online_time":9,"last_online":3}]}"#,
        );
        assert_eq!(s.players_online, 1);
        assert_eq!(s.players["a"].joined_tick, Some(50));
        assert_eq!(s.players["b"].online_time, 9);
    }

    #[test]
    fn first_session_sets_live_start_once() {
        let mut s = WorldState::new("w");
        let session = r#"{"type":"session","world":"w","ticks_played":10,"game_version":"2.1.24","mod_version":"2.0.0","seed":1,"multiplayer":true,"interval":3600,"speed":1,"tick":TICK}"#;
        apply(&mut s, &session.replace("TICK", "500"));
        apply(&mut s, &session.replace("TICK", "900"));
        assert_eq!(s.live_start, Some(500));
        assert_eq!(s.session.as_ref().unwrap().tick, 900);
    }

    #[test]
    fn research_keeps_last_finished() {
        let mut s = WorldState::new("w");
        apply(&mut s, r#"{"type":"research_finished","name":"automation","level":1,"tick":5}"#);
        apply(
            &mut s,
            r#"{"type":"research","current":"logistics","progress":0.5,"queue":["logistics"],"researched":3,"total":200,"tick":6}"#,
        );
        let r = s.research.unwrap();
        assert_eq!(r.last_finished.as_deref(), Some("automation"));
        assert_eq!(r.current.as_deref(), Some("logistics"));
    }

    #[test]
    fn rewind_bumps_epoch_and_clears_online() {
        let mut s = WorldState::new("w");
        apply(&mut s, r#"{"type":"player","event":"joined","name":"cam","tick":100}"#);
        s.rewind(50);
        assert_eq!(s.epoch, 1);
        assert_eq!(s.last_tick, 50);
        assert!(!s.players["cam"].online);
        assert_eq!(s.players["cam"].joined_tick, None);
    }
}
