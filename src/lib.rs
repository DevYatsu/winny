//! winny: a voice assistant daemon.
//!
//! `core` holds the OS-independent logic. Platform adapters live beside it
//! and depend inward on `core`, never the other way round.

pub mod adapters;
pub mod core;

#[cfg(target_os = "macos")]
pub mod macos;
