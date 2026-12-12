//! Thin terminal client for the Sweaty Shop engine.
//!
//! It reduces [`sweatshop_core::Event`] into view state and renders it. It owns
//! no agent logic and makes no network call.
//!
//! Hands off the keyboard holds by construction. The live half of the model and
//! the boss's half are separate types, and the reducer can only reach the live
//! half. See `model.rs`.

pub mod app;
pub mod cheatsheet;
pub mod composer;
pub mod highlight;
pub mod keymap;
pub mod keys;
pub mod model;
pub mod popups;
pub mod term;
pub mod theme;
pub mod views;
pub mod watch;
pub mod wrap;
