//! Reads a reply aloud, on request.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2_avf_audio::{AVSpeechBoundary, AVSpeechSynthesizer, AVSpeechUtterance};
use objc2_foundation::NSString;

use crate::core::markdown::{self, Block};

thread_local! {
    static VOICE: RefCell<Option<Retained<AVSpeechSynthesizer>>> = const { RefCell::new(None) };
}

/// Speaks the reply without its Markdown marks. Code is not read out.
/// Must be called on the main thread.
pub fn read(reply: &str) {
    let text: String = markdown::parse(reply)
        .into_iter()
        .filter_map(|block| match block {
            Block::Text(spans) => Some(spans.into_iter().map(|s| s.text).collect::<String>()),
            Block::Code { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    stop();
    // SAFETY: plain initializers; the synthesizer is kept while it speaks.
    unsafe {
        let synthesizer = AVSpeechSynthesizer::new();
        let utterance = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(&text));
        synthesizer.speakUtterance(&utterance);
        VOICE.with(|voice| *voice.borrow_mut() = Some(synthesizer));
    }
}

pub fn stop() {
    if let Some(synthesizer) = VOICE.with(|voice| voice.borrow_mut().take()) {
        // SAFETY: a plain method on a live object.
        unsafe { synthesizer.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate) };
    }
}
