//! View model, formatting, macOS floating overlay, and auxiliary windows.

pub mod highlight;
pub mod markdown;
pub mod presentation;
pub mod view;

#[cfg(target_os = "macos")]
pub mod button;
#[cfg(target_os = "macos")]
pub mod glass;
#[cfg(target_os = "macos")]
pub mod glyph;
#[cfg(target_os = "macos")]
pub mod panel;
#[cfg(target_os = "macos")]
pub mod prompt_window;
#[cfg(target_os = "macos")]
pub mod render;
#[cfg(target_os = "macos")]
pub mod rich;
#[cfg(target_os = "macos")]
pub mod settings_window;
#[cfg(target_os = "macos")]
pub mod sheet;
#[cfg(target_os = "macos")]
pub mod speech;
#[cfg(target_os = "macos")]
pub mod stats_window;
#[cfg(target_os = "macos")]
pub mod status_bar;
