//! factorio-stats daemon: tails the factorio-stats mod's output files into SQLite and serves a dashboard API, and
//! (optionally) sends control requests to the game.

pub mod api;
pub mod control;
pub mod db;
pub mod ingest;
pub mod protocol;
pub mod query;
pub mod state;
pub mod tail;
pub mod tiers;
