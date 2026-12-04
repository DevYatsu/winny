//! Logging to stderr and `~/Library/Logs/winny.log`.
//!
//! A bundled app has no terminal, so the file is where its messages end up.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn write(message: &str) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    eprintln!("winny: {message}");
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let path = PathBuf::from(home).join("Library/Logs/winny.log");
    // Logging is best effort: there is nowhere to report a logging failure.
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{seconds} {message}");
    }
}

macro_rules! log {
    ($($arg:tt)*) => { $crate::macos::log::write(&format!($($arg)*)) };
}
pub(crate) use log;
