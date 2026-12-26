//! Records written by the factorio-stats mod, one JSON object per line. See `docs/protocol.md`.
//!
//! The mod's JSON encoder, like `helpers.table_to_json`, writes an empty Lua table as `{}` even where an array
//! is meant, so every list field accepts an empty object as well.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

/// The protocol version this daemon understands. Matches `output.PROTOCOL` in the mod.
pub const PROTOCOL: u32 = 1;

/// `{ quality: { prototype name: cumulative count } }`
pub type Counts = BTreeMap<String, BTreeMap<String, f64>>;

/// The header of a batch of records sent over UDP. In a file it comes before a batch that was sent but not
/// confirmed, which may therefore be stored already.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Packet {
    pub tick: u64,
    pub world: String,
    pub stream: String,
    /// The batch's number in its stream, from 1.
    pub seq: u64,
    /// The oldest batch not yet confirmed when this was sent.
    pub from: u64,
    /// Which piece of the batch follows, from 1.
    pub part: u32,
    pub parts: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Record {
    Segment {
        tick: u64,
        protocol: u32,
        world: String,
        session: u64,
        index: u32,
    },
    Session(Session),
    Players {
        tick: u64,
        #[serde(deserialize_with = "lua_list")]
        players: Vec<PlayerSnapshot>,
    },
    Player {
        tick: u64,
        event: PlayerEvent,
        name: Option<String>,
        reason: Option<String>,
    },
    Surfaces {
        tick: u64,
        #[serde(deserialize_with = "lua_list")]
        surfaces: Vec<Surface>,
    },
    Heartbeat {
        tick: u64,
        ticks_played: u64,
        speed: f64,
        paused: bool,
        players_online: u32,
        rockets_launched: u64,
    },
    Evolution {
        tick: u64,
        surfaces: BTreeMap<String, Evolution>,
    },
    Research {
        tick: u64,
        current: Option<String>,
        progress: Option<f64>,
        #[serde(deserialize_with = "lua_list")]
        queue: Vec<String>,
        researched: u32,
        total: u32,
    },
    ResearchFinished {
        tick: u64,
        name: String,
        level: Option<u32>,
    },
    RocketLaunched {
        tick: u64,
        surface: Option<String>,
    },
    Flow(Flow),
    BackfillStart {
        tick: u64,
        id: u32,
        steps: u32,
    },
    Backfill(Backfill),
    BackfillDone {
        tick: u64,
        id: u32,
    },
    Packet(Packet),
    /// In a file: the records after this belong to no batch.
    PacketsEnd {
        tick: u64,
    },
    /// A record type from a newer mod. Skipped, not an error.
    #[serde(other)]
    Unknown,
}

impl Record {
    pub fn tick(&self) -> Option<u64> {
        Some(match self {
            Record::Segment { tick, .. }
            | Record::Players { tick, .. }
            | Record::Player { tick, .. }
            | Record::Surfaces { tick, .. }
            | Record::Heartbeat { tick, .. }
            | Record::Evolution { tick, .. }
            | Record::Research { tick, .. }
            | Record::ResearchFinished { tick, .. }
            | Record::RocketLaunched { tick, .. }
            | Record::BackfillStart { tick, .. }
            | Record::BackfillDone { tick, .. } => *tick,
            Record::Session(s) => s.tick,
            Record::Flow(f) => f.tick,
            Record::Backfill(b) => b.tick,
            Record::Packet(p) => p.tick,
            Record::PacketsEnd { tick } => *tick,
            Record::Unknown => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub tick: u64,
    pub world: String,
    pub ticks_played: u64,
    pub game_version: String,
    pub mod_version: String,
    #[serde(default)]
    pub mods: BTreeMap<String, String>,
    pub seed: u64,
    pub multiplayer: bool,
    /// Ticks between collection cycles.
    pub interval: u64,
    pub speed: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub name: String,
    pub index: u32,
    pub online: bool,
    /// Total ticks this player has been online in this save.
    pub online_time: u64,
    pub last_online: u64,
    #[serde(default)]
    pub admin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerEvent {
    Joined,
    Left,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Surface {
    pub name: String,
    pub index: u32,
    pub planet: Option<String>,
    pub platform: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Evolution {
    pub factor: f64,
    pub time: f64,
    pub pollution: f64,
    pub spawners: f64,
}

/// Cumulative counters for one surface and statistics kind. With `full`, this is every counter (the first
/// read of a session); without, only the counters that changed since the previous record for this stream.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Flow {
    pub tick: u64,
    pub surface: String,
    pub kind: String,
    pub full: bool,
    pub input: Counts,
    pub output: Counts,
}

/// One prototype's history at one precision, read at `tick`. The game closes samples on multiples of `span`
/// and only reports closed ones, so index 0 is the newest closed sample, `[anchor - span, anchor)` with
/// `anchor` from [`Backfill::anchor`], and index i covers `[anchor - (i + 1) * span, anchor - i * span)`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Backfill {
    pub tick: u64,
    pub id: u32,
    pub surface: String,
    pub kind: String,
    pub precision: String,
    pub span: u64,
    pub name: String,
    pub quality: String,
    #[serde(deserialize_with = "lua_list")]
    pub input: Vec<f64>,
    #[serde(deserialize_with = "lua_list")]
    pub output: Vec<f64>,
}

impl Backfill {
    /// End of the newest closed sample. A sample closes at the end of the tick that reaches a multiple of
    /// `span`, after scripts run, so a read at exactly a multiple does not see that sample yet.
    pub fn anchor(&self) -> u64 {
        self.tick.saturating_sub(1) / self.span * self.span
    }
}

/// Backfill precision levels, finest first, as `(name, ticks per sample)`. Each level holds 300 samples.
pub const PRECISIONS: [(&str, u64); 5] = [
    ("one_hour", 720),
    ("ten_hours", 7_200),
    ("fifty_hours", 36_000),
    ("two_hundred_fifty_hours", 180_000),
    ("one_thousand_hours", 720_000),
];
pub const SAMPLES_PER_PRECISION: u64 = 300;

/// A list that may arrive as `{}` when empty.
fn lua_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ListOrEmpty<T> {
        List(Vec<T>),
        Empty(BTreeMap<String, serde::de::IgnoredAny>),
    }
    match ListOrEmpty::deserialize(deserializer)? {
        ListOrEmpty::List(v) => Ok(v),
        ListOrEmpty::Empty(m) if m.is_empty() => Ok(Vec::new()),
        ListOrEmpty::Empty(_) => Err(serde::de::Error::custom("expected a list")),
    }
}

pub fn parse(line: &str) -> Result<Record, serde_json::Error> {
    serde_json::from_str(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_records_written_by_the_mod() {
        // Lines copied from a real game run.
        let segment =
            parse(r#"{"type":"segment","tick":0,"protocol":1,"world":"bb11523d-0","session":0,"index":1}"#).unwrap();
        assert_eq!(segment, Record::Segment { tick: 0, protocol: 1, world: "bb11523d-0".into(), session: 0, index: 1 });
        let session = parse(
            r#"{"type":"session","world":"bb11523d-0","ticks_played":0,"game_version":"2.1.24","mod_version":"2.0.0","mods":{"base":"2.1.24","factorio-stats":"2.0.0"},"seed":3138474557,"multiplayer":false,"interval":3600,"speed":1,"tick":0}"#,
        )
        .unwrap();
        let Record::Session(s) = session else { panic!("not a session") };
        assert_eq!(s.seed, 3_138_474_557);
        assert_eq!(s.interval, 3600);
        let players = parse(
            r#"{"type":"players","players":[{"name":"","index":1,"online":true,"online_time":0,"last_online":0,"admin":true}],"tick":0}"#,
        )
        .unwrap();
        assert!(matches!(players, Record::Players { ref players, .. } if players.len() == 1));
    }

    #[test]
    fn empty_lua_tables_are_empty_lists() {
        let r = parse(r#"{"type":"players","players":{},"tick":5}"#).unwrap();
        assert_eq!(r, Record::Players { tick: 5, players: vec![] });
        let r = parse(
            r#"{"type":"backfill","tick":9,"id":1,"surface":"nauvis","kind":"item","precision":"one_hour","span":720,"name":"a","quality":"normal","input":[1,2],"output":{}}"#,
        )
        .unwrap();
        let Record::Backfill(b) = r else { panic!() };
        assert_eq!(b.input, vec![1.0, 2.0]);
        assert!(b.output.is_empty());
    }

    #[test]
    fn non_empty_object_is_not_a_list() {
        assert!(parse(r#"{"type":"players","players":{"a":1},"tick":5}"#).is_err());
    }

    #[test]
    fn flow_counts_by_quality() {
        let r = parse(
            r#"{"type":"flow","tick":10,"surface":"nauvis","kind":"item","full":true,"input":{"normal":{"iron-plate":50},"uncommon":{"iron-plate":20}},"output":{}}"#,
        )
        .unwrap();
        let Record::Flow(f) = r else { panic!() };
        assert_eq!(f.input["uncommon"]["iron-plate"], 20.0);
        assert!(f.output.is_empty());
    }

    #[test]
    fn backfill_anchor_is_the_last_closed_sample_boundary() {
        let b = |tick| Backfill {
            tick,
            id: 1,
            surface: String::new(),
            kind: String::new(),
            precision: "one_hour".into(),
            span: 720,
            name: String::new(),
            quality: String::new(),
            input: vec![],
            output: vec![],
        };
        // Observed in game: at tick 7200 the [6480, 7200) sample is not reported yet; at 7201 it is.
        assert_eq!(b(7200).anchor(), 6480);
        assert_eq!(b(7201).anchor(), 7200);
        assert_eq!(b(7919).anchor(), 7200);
    }

    #[test]
    fn unknown_types_are_skipped_not_errors() {
        assert_eq!(parse(r#"{"type":"from_the_future","tick":1,"x":[1]}"#).unwrap(), Record::Unknown);
    }
}
