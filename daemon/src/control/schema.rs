//! JSON Schema (2020-12) for an action's arguments, from the parameter spec the mod registered (see
//! `control-mod/scripts/params.lua`), so web clients can build forms and check input before sending. The mod
//! still validates everything; game objects (surfaces, players, prototypes) can only be checked there.

use serde_json::{Map, Value, json};

use super::protocol;

const DEFAULT_MAX_LENGTH: u64 = 1000;
const MAX_COORDINATE: f64 = 1_000_000.0;
const SIGNAL_TYPES: &[&str] =
    &["item", "fluid", "virtual", "entity", "recipe", "space-location", "asteroid-chunk", "quality"];

fn name_or_index(what: &str) -> Value {
    json!({ "description": format!("{what} name or index"), "type": ["string", "integer"] })
}

fn param(spec: &Value) -> Value {
    let mut schema = match spec["type"].as_str().unwrap_or_default() {
        "string" => {
            let max = spec["max_length"].as_u64().unwrap_or(DEFAULT_MAX_LENGTH);
            // maxLength counts characters; the mod counts bytes. Rich text is truncated rather than refused.
            if spec["rich_text"].as_bool() == Some(true) {
                json!({ "type": "string" })
            } else {
                json!({ "type": "string", "maxLength": max })
            }
        }
        t @ ("integer" | "number") => {
            let mut s = json!({ "type": t });
            if let Some(min) = spec.get("min").filter(|v| v.is_number()) {
                s["minimum"] = min.clone();
            }
            if let Some(max) = spec.get("max").filter(|v| v.is_number()) {
                s["maximum"] = max.clone();
            }
            s
        }
        "boolean" => json!({ "type": "boolean" }),
        "enum" => json!({ "enum": protocol::list(&spec["values"]) }),
        "signal" => json!({
            "type": "object",
            "properties": {
                "type": { "enum": SIGNAL_TYPES, "default": "item" },
                "name": { "type": "string" },
                "quality": { "type": "string" },
            },
            "required": ["name"],
        }),
        "position" => json!({
            "type": "object",
            "properties": {
                "x": { "type": "number", "minimum": -MAX_COORDINATE, "maximum": MAX_COORDINATE },
                "y": { "type": "number", "minimum": -MAX_COORDINATE, "maximum": MAX_COORDINATE },
            },
            "required": ["x", "y"],
        }),
        "surface" => name_or_index("Surface"),
        "player" => name_or_index("Player"),
        "force" => name_or_index("Force"),
        "entity-prototype" => json!({ "type": "string", "description": "Entity prototype name" }),
        "item" => json!({ "type": "string", "description": "Item name" }),
        // "json" and anything newer: any value.
        _ => json!({}),
    };
    let Value::Object(obj) = &mut schema else { unreachable!("every arm builds an object") };
    if let Some(d) = spec["description"].as_str() {
        obj.insert("description".into(), d.into());
    }
    if let Some(d) = spec.get("default").filter(|v| !v.is_null()) {
        obj.insert("default".into(), d.clone());
    }
    obj.insert("x-fctl-type".into(), spec["type"].clone());
    schema
}

/// The schema of an action's `args` object.
pub fn args_schema(params: &Value) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for (name, spec) in protocol::object(params) {
        if spec["optional"].as_bool() != Some(true) && spec.get("default").is_none_or(Value::is_null) {
            required.push(Value::String(name.clone()));
        }
        properties.insert(name, param(&spec));
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_schemas_from_mod_specs() {
        let s = args_schema(&json!({
            "text": { "type": "string", "max_length": 200, "rich_text": false, "optional": false },
            "count": { "type": "integer", "min": 1, "max": 50, "default": 5, "optional": false },
            "kind": { "type": "enum", "values": ["small", "big"], "optional": true },
            "where": { "type": "position", "optional": false, "description": "Map position" },
        }));
        assert_eq!(s["properties"]["text"]["maxLength"], 200);
        assert_eq!(s["properties"]["count"]["maximum"], 50);
        assert_eq!(s["properties"]["kind"]["enum"], json!(["small", "big"]));
        assert_eq!(s["properties"]["where"]["description"], "Map position");
        assert_eq!(s["required"], json!(["text", "where"]));
        // Lua's empty table.
        assert_eq!(args_schema(&json!([]))["properties"], json!({}));
    }
}
