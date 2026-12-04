//! Synthetic key events with `enigo`, which needs Accessibility access.

use dispatch2::run_on_main;
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use objc2_app_kit::{NSPasteboard, NSWorkspace};

use crate::adapters::tools::selection::Desktop;

pub struct MacDesktop;

/// The keyboard layout APIs behind `enigo` must run on the main thread.
fn on_main<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    run_on_main(move |_| work())
}

fn command(letter: char) -> Result<(), String> {
    on_main(move || {
        let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;
        enigo
            .key(Key::Meta, Direction::Press)
            .map_err(|e| e.to_string())?;
        let pressed = enigo.key(Key::Unicode(letter), Direction::Click);
        // Command is released even when the letter fails.
        enigo
            .key(Key::Meta, Direction::Release)
            .map_err(|e| e.to_string())?;
        pressed.map_err(|e| e.to_string())
    })
}

impl Desktop for MacDesktop {
    fn can_send_keys(&self) -> bool {
        // Creating `Enigo` fails without permission, and asks macOS to prompt.
        on_main(|| Enigo::new(&Settings::default()).is_ok())
    }

    fn frontmost_app(&self) -> Option<i32> {
        on_main(|| {
            NSWorkspace::sharedWorkspace()
                .frontmostApplication()
                .map(|app| app.processIdentifier())
        })
    }

    fn clipboard_revision(&self) -> i64 {
        NSPasteboard::generalPasteboard().changeCount() as i64
    }

    fn send_copy(&self) -> Result<(), String> {
        command('c')
    }

    fn send_paste(&self) -> Result<(), String> {
        command('v')
    }
}
