//! factorio-stats daemon: tails the factorio-stats mod's output files into SQLite and serves a dashboard API.

pub mod api;
pub mod db;
pub mod fine;
pub mod ingest;
pub mod planets;
pub mod protocol;
pub mod query;
pub mod rcon;
pub mod state;
pub mod supervise;
pub mod tail;
pub mod tiers;
pub mod transport;
