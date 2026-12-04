//! Plays the synthesized chimes.

use std::cell::RefCell;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSSound;
use objc2_foundation::NSData;

use super::log::log;
use crate::core::chime::{self, Chime};

thread_local! {
    /// Keeps the sound alive while it plays.
    static PLAYING: RefCell<Option<Retained<NSSound>>> = const { RefCell::new(None) };
}

/// Must be called on the main thread.
pub fn play(which: Chime) {
    let data = NSData::with_bytes(&chime::wav(which));
    match NSSound::initWithData(NSSound::alloc(), &data) {
        Some(sound) => {
            sound.play();
            PLAYING.with(|playing| *playing.borrow_mut() = Some(sound));
        }
        None => log!("could not play the {which:?} chime"),
    }
}
