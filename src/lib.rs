//! seer — read-only container log query for agents.
//!
//! Stateless: Docker is the source of truth. seer reads container logs through a
//! GET-only socket-proxy sidecar and never stores, caches or logs log content.

pub mod app;
pub mod config;
pub mod docker;
pub mod logs;
pub mod server;
