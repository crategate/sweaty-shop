//! Headless agent engine for Sweaty Shop.
//!
//! One tokio task per agent. Everything that happens is an [`event::Event`] on
//! an append-only per shift log, replayed to restore state. No TUI types here.

pub mod agent;
pub mod bookshelf;
pub mod budget;
pub mod catalog;
pub mod config;
pub mod ctx;
pub mod event;
pub mod jev;
pub mod memory;
pub mod planning;
pub mod ping;
pub mod policy;
pub mod prompt;
pub mod router;
pub mod provider;
pub mod scrub;
pub mod secrets;
pub mod shift;
pub mod staff;
pub mod swarm;
pub mod tools;
pub mod web;
pub mod workorder;

pub use event::{AgentId, Bus, Charge, Event, Usage};
