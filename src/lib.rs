//! winny: a voice assistant daemon.
//!
//! Modules follow the runtime flow of the app:
//! `config` -> `session` -> `listen` -> `llm` -> `tools` -> `ui`.
//! Platform-specific adapters live beside the pure logic they implement and
//! are gated with `#[cfg(target_os = "macos")]`.

pub mod config;
pub mod listen;
pub mod llm;
pub mod session;
pub mod stats;
pub mod tools;
pub mod ui;

#[cfg(target_os = "macos")]
pub mod app;
#[cfg(target_os = "macos")]
pub mod log;
