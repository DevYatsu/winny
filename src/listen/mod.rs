//! Voice capture, audio ducking, endpointing, and chimes.

pub mod chime;
pub mod endpoint;
pub mod languages;
pub mod level;

#[cfg(target_os = "macos")]
pub mod audio;
#[cfg(target_os = "macos")]
pub mod listener;
#[cfg(target_os = "macos")]
pub mod sound;
