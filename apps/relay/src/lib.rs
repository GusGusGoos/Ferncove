//! ferncove-relay: observation-only remote relay for Ferncove Luanti players.
//!
//! Data flow is one-way: Luanti server mod (`ferncove_observer`) publishes
//! zlib-compressed observation batches over HTTPS; the owner-run relay keeps
//! only the latest 8 batches / 1 MiB in memory; the AI-host observer mirrors
//! the latest validated `PlayerState` to `<run>/state.json`.  Actions never
//! traverse the relay.

pub mod auth;
pub mod client;
pub mod error;
pub mod http;
pub mod protocol;
pub mod server;
pub mod store;
pub mod validate;
