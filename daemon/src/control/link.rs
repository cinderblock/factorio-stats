//! How commands reach the game. [`GameLink`] is the seam; [`RconLink`] is the real backend.
//!
//! The link moves one console command and its reply. It knows nothing of the control protocol on top, and it
//! never retries by itself: a command whose reply was lost may still have run in the game, so only the caller,
//! with its request ids (which the mod deduplicates), can decide whether resending is safe.

use std::future::Future;
use std::time::Duration;

use tokio::sync::Mutex;
use tracing::{info, warn};

use super::rcon::{Rcon, RconError};

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    /// Not delivered, or delivered without a reply. The command may or may not have run.
    #[error("game unreachable: {0}")]
    Unavailable(String),
    /// Retrying won't help until the configuration changes.
    #[error("game link misconfigured: {0}")]
    Config(String),
}

pub trait GameLink: Send + Sync {
    /// Run one console command (e.g. `/fctl {...}`) and return what the game printed back.
    fn send(&self, command: &str) -> impl Future<Output = Result<String, LinkError>> + Send;
}

pub struct RconLink {
    addr: String,
    password: String,
    timeout: Duration,
    conn: Mutex<Option<Rcon>>,
}

impl RconLink {
    /// Connects lazily, on the first command.
    pub fn new(addr: impl Into<String>, password: impl Into<String>, timeout: Duration) -> Self {
        RconLink { addr: addr.into(), password: password.into(), timeout, conn: Mutex::new(None) }
    }

    async fn send_inner(&self, command: &str) -> Result<String, LinkError> {
        let mut guard = self.conn.lock().await;
        if guard.is_none() {
            let rcon = Rcon::connect(&self.addr, &self.password).await.map_err(|e| match e {
                RconError::Auth => LinkError::Config(e.to_string()),
                e => LinkError::Unavailable(format!("connecting to {}: {e}", self.addr)),
            })?;
            info!(addr = %self.addr, "RCON connected");
            *guard = Some(rcon);
        }
        let rcon = guard.as_mut().expect("connected above");
        match rcon.command(command).await {
            Ok(reply) => Ok(reply),
            Err(e) => {
                *guard = None;
                warn!(error = %e, "RCON connection dropped");
                Err(LinkError::Unavailable(e.to_string()))
            }
        }
    }
}

impl GameLink for RconLink {
    async fn send(&self, command: &str) -> Result<String, LinkError> {
        match tokio::time::timeout(self.timeout, self.send_inner(command)).await {
            Ok(result) => result,
            Err(_) => {
                // The half-finished exchange leaves the stream out of step; start over next time.
                *self.conn.lock().await = None;
                Err(LinkError::Unavailable(format!("no reply within {:?}", self.timeout)))
            }
        }
    }
}
