//! How records get from the game to the ingestor. Two backends:
//!
//! - [`crate::tail::Tailer`]: follows the files the mod writes into `script-output`. The daemon runs next
//!   to a server it does not control.
//! - [`crate::supervise::Supervisor`]: runs the server itself and reads records from its standard output, so
//!   they arrive as soon as they are printed and nothing touches the disk.

use std::time::Duration;

use anyhow::Result;

use crate::ingest::Ingestor;

pub trait Transport: Send {
    /// Apply the records that are available, waiting up to `wait` for some. Returns the worlds that changed.
    /// An error that is a [`Stopped`] is final; others are worth retrying.
    fn poll(&mut self, ingestor: &mut Ingestor, wait: Duration) -> Result<Vec<String>>;

    /// Stop cleanly, applying any last records.
    fn shutdown(&mut self, ingestor: &mut Ingestor) -> Result<()>;
}

/// The source is gone for good (the supervised server exited); the daemon should exit too.
#[derive(Debug)]
pub struct Stopped(pub String);

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Stopped {}

impl Transport for crate::tail::Tailer {
    fn poll(&mut self, ingestor: &mut Ingestor, wait: Duration) -> Result<Vec<String>> {
        let changed = crate::tail::Tailer::poll(self, ingestor)?;
        std::thread::sleep(wait);
        Ok(changed)
    }

    fn shutdown(&mut self, _: &mut Ingestor) -> Result<()> {
        Ok(())
    }
}
