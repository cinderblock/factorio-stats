//! factorio-stats daemon: stores the factorio-stats mod's records in SQLite and serves a dashboard API.

pub mod api;
pub mod db;
pub mod fine;
pub mod ingest;
pub mod planets;
pub mod protocol;
pub mod query;
pub mod state;
pub mod tail;
pub mod tiers;
pub mod transport;
pub mod udp;
