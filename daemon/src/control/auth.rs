//! Principals, roles and API tokens.
//!
//! Each caller gets its own token (`fctl_` + 64 hex digits from the OS's CSPRNG). Only its SHA-256 is stored:
//! tokens are random and long, so a plain hash is the standard choice (no salt or KDF needed).

use std::fmt;
use std::str::FromStr;

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// What a principal may do, weakest first. Must match the mod's `scripts/roles.lua`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Observe,
    Interact,
    Player,
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Observe => "observe",
            Role::Interact => "interact",
            Role::Player => "player",
            Role::Admin => "admin",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Role {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "observe" => Role::Observe,
            "interact" => Role::Interact,
            "player" => Role::Player,
            "admin" => Role::Admin,
            _ => bail!("unknown role {s:?} (observe, interact, player, admin)"),
        })
    }
}

/// An authenticated caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Principal {
    pub name: String,
    pub role: Role,
    /// If set, only these actions (exact names, or prefixes ending in `*`).
    pub actions: Option<Vec<String>>,
}

impl Principal {
    pub fn may_call(&self, action: &str) -> bool {
        self.actions.as_ref().is_none_or(|allowed| {
            allowed.iter().any(|a| match a.strip_suffix('*') {
                Some(prefix) => action.starts_with(prefix),
                None => a == action,
            })
        })
    }
}

/// Principal names travel to the mod, which accepts `[A-Za-z0-9_-.@:]`, at most 64 bytes.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.@:".contains(&b))
}

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Create a principal, or replace a revoked one's token (rotation keeps the name, so the audit trail continues).
/// Returns the token, which is shown once and never stored.
pub fn create(conn: &Connection, name: &str, role: Role, actions: Option<&[String]>) -> Result<String> {
    if !valid_name(name) {
        bail!("principal names are 1-64 of A-Z a-z 0-9 _ - . @ :");
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no OS randomness: {e}"))?;
    let token = format!("fctl_{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let actions = actions.map(serde_json::to_string).transpose()?;
    let changed = conn.execute(
        "INSERT INTO tokens (name, hash, role, actions, created_ms) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (name) DO UPDATE SET
             hash = excluded.hash, role = excluded.role, actions = excluded.actions,
             created_ms = excluded.created_ms, revoked_ms = NULL
         WHERE revoked_ms IS NOT NULL",
        params![name, hash(&token), role.as_str(), actions, now_ms()],
    )?;
    if changed == 0 {
        bail!("principal {name:?} already has an active token; revoke it first");
    }
    Ok(token)
}

/// The principal a token belongs to, if it is valid and not revoked.
pub fn authenticate(conn: &Connection, token: &str) -> Result<Option<Principal>> {
    if !token.starts_with("fctl_") {
        return Ok(None);
    }
    let row: Option<(String, String, Option<String>)> = conn
        .query_row(
            "SELECT name, role, actions FROM tokens WHERE hash = ?1 AND revoked_ms IS NULL",
            [hash(token)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    row.map(|(name, role, actions)| {
        Ok(Principal { name, role: role.parse()?, actions: actions.map(|a| serde_json::from_str(&a)).transpose()? })
    })
    .transpose()
}

#[derive(Debug, Serialize)]
pub struct TokenInfo {
    pub name: String,
    pub role: String,
    pub actions: Option<String>,
    pub created_ms: i64,
    pub revoked_ms: Option<i64>,
}

pub fn list(conn: &Connection) -> Result<Vec<TokenInfo>> {
    let mut stmt = conn.prepare("SELECT name, role, actions, created_ms, revoked_ms FROM tokens ORDER BY name")?;
    let rows = stmt.query_map([], |r| {
        Ok(TokenInfo {
            name: r.get(0)?,
            role: r.get(1)?,
            actions: r.get(2)?,
            created_ms: r.get(3)?,
            revoked_ms: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Revoke a principal's token. Returns whether one was active.
pub fn revoke(conn: &Connection, name: &str) -> Result<bool> {
    Ok(conn
        .execute("UPDATE tokens SET revoked_ms = ?2 WHERE name = ?1 AND revoked_ms IS NULL", params![name, now_ms()])?
        > 0)
}

/// Wall-clock time in unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        super::super::db::migrate(&conn).unwrap();
        conn
    }

    #[test]
    fn tokens_authenticate_until_revoked() {
        let conn = db();
        let token = create(&conn, "twitch-bot", Role::Interact, None).unwrap();
        assert!(token.starts_with("fctl_") && token.len() == 69);
        let p = authenticate(&conn, &token).unwrap().unwrap();
        assert_eq!((p.name.as_str(), p.role), ("twitch-bot", Role::Interact));
        assert_eq!(authenticate(&conn, "fctl_nope").unwrap(), None);
        assert_eq!(authenticate(&conn, "garbage").unwrap(), None);
        assert!(revoke(&conn, "twitch-bot").unwrap());
        assert_eq!(authenticate(&conn, &token).unwrap(), None);
        assert!(!revoke(&conn, "twitch-bot").unwrap(), "already revoked");
    }

    #[test]
    fn names_are_unique_and_rotate() {
        let conn = db();
        let old = create(&conn, "a", Role::Admin, None).unwrap();
        assert!(create(&conn, "a", Role::Admin, None).is_err());
        assert!(revoke(&conn, "a").unwrap());
        let new = create(&conn, "a", Role::Observe, None).unwrap();
        assert!(authenticate(&conn, &old).unwrap().is_none());
        assert_eq!(authenticate(&conn, &new).unwrap().unwrap().role, Role::Observe);
        assert!(create(&conn, "bad name", Role::Admin, None).is_err());
        assert!(create(&conn, &"x".repeat(65), Role::Admin, None).is_err());
    }

    #[test]
    fn action_allowlists() {
        let conn = db();
        let token = create(&conn, "bot", Role::Admin, Some(&["fctl.chat".into(), "chaos.*".into()])).unwrap();
        let p = authenticate(&conn, &token).unwrap().unwrap();
        assert!(p.may_call("fctl.chat"));
        assert!(p.may_call("chaos.meteor"));
        assert!(!p.may_call("fctl.say"));
        let open = Principal { name: "x".into(), role: Role::Observe, actions: None };
        assert!(open.may_call("anything"));
    }

    #[test]
    fn roles_order_and_parse() {
        assert!(Role::Admin > Role::Player && Role::Player > Role::Interact && Role::Interact > Role::Observe);
        assert_eq!("player".parse::<Role>().unwrap(), Role::Player);
        assert!("root".parse::<Role>().is_err());
    }
}
