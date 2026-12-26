//! How records get from the game to the ingestor. Two backends:
//!
//! - [`crate::tail::Tailer`]: follows the files the mod writes into `script-output`.
//! - [`crate::udp::UdpLink`]: receives them over UDP, for a server started with `--enable-lua-udp`, and
//!   follows the files whenever the mod writes there instead.

use std::time::Duration;

use anyhow::Result;

use crate::ingest::Ingestor;

pub trait Transport: Send {
    /// Apply the records that are available, waiting up to `wait` for some. Returns the worlds that changed.
    /// Errors are worth retrying.
    fn poll(&mut self, ingestor: &mut Ingestor, wait: Duration) -> Result<Vec<String>>;

    /// Something the operator should fix although records still arrive.
    fn warning(&self) -> Option<String> {
        None
    }
}

impl Transport for crate::tail::Tailer {
    fn poll(&mut self, ingestor: &mut Ingestor, wait: Duration) -> Result<Vec<String>> {
        let changed = crate::tail::Tailer::poll(self, ingestor)?;
        std::thread::sleep(wait);
        Ok(changed)
    }
}
