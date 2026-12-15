//! Records the factorio-control mod writes to `script-output/factorio-control/` (see docs/control-protocol.md).
//!
//! Lua writes an empty table as `{}`, so every list field may arrive as `{}`; [`list`] reads either.

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub tick: u64,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Segment {
        protocol: u32,
    },
    Session {
        world: String,
    },
    Heartbeat {
        ticks_played: u64,
        players_online: u32,
        queued: u32,
        /// Ticks between heartbeats (the `fctl-heartbeat-interval` setting).
        interval: Option<u32>,
    },
    Registry {
        actions: Value,
        events: Value,
        errors: Value,
    },
    Links {
        links: Value,
    },
    Link {
        event: String,
        principal: String,
        index: u32,
        player: Option<String>,
    },
    Lockdown {
        on: bool,
    },
    Result {
        id: String,
        action: String,
        principal: String,
        ok: bool,
        result: Option<Value>,
        error: Option<Value>,
    },
    Signals {
        channel: String,
        full: bool,
        inputs: Value,
    },
    Outputs {
        channel: String,
        outputs: Value,
    },
    Channel {
        channel: String,
        read_role: String,
        write_role: String,
        outputs: Option<Value>,
    },
    Event {
        topic: String,
        data: Option<Value>,
    },
    #[serde(other)]
    Unknown,
}

pub fn parse(line: &str) -> Result<Option<Record>, serde_json::Error> {
    let record: Record = serde_json::from_str(line)?;
    Ok(if matches!(record.kind, Kind::Unknown) { None } else { Some(record) })
}

/// A JSON list, or Lua's `{}` for an empty one.
pub fn list(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(items) => items.clone(),
        _ => Vec::new(),
    }
}

/// A JSON object, or `[]`/`{}` for an empty one.
pub fn object(v: &Value) -> serde_json::Map<String, Value> {
    match v {
        Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_records_from_the_mod() {
        // Lines from a real game run.
        let r = parse(r#"{"type":"heartbeat","ticks_played":120,"players_online":0,"queued":0,"tick":120}"#)
            .unwrap()
            .unwrap();
        assert_eq!(r.tick, 120);
        assert!(matches!(r.kind, Kind::Heartbeat { ticks_played: 120, .. }));
        let r = parse(
            r#"{"type":"result","id":"t3","action":"fctl.chat","principal":"test","ok":false,"error":{"code":"invalid_args","message":"missing argument text"},"tick":64}"#,
        )
        .unwrap()
        .unwrap();
        let Kind::Result { ok, error, .. } = r.kind else { panic!() };
        assert!(!ok);
        assert_eq!(error.unwrap()["code"], "invalid_args");
        assert!(parse(r#"{"type":"something_new","tick":1}"#).unwrap().is_none());
    }

    #[test]
    fn empty_lua_tables() {
        let r = parse(r#"{"type":"signals","channel":"a","full":true,"inputs":{},"tick":1}"#).unwrap().unwrap();
        let Kind::Signals { inputs, .. } = r.kind else { panic!() };
        assert!(list(&inputs).is_empty());
        assert!(object(&Value::Array(vec![])).is_empty());
    }
}
