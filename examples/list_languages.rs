//! Prints the speech languages the settings window offers on this Mac, and
//! whether the recognizer accepts each one for on-device use.

use objc2::AnyThread;
use objc2_foundation::{NSLocale, NSString};
use objc2_speech::SFSpeechRecognizer;

fn on_device(tag: &str) -> &'static str {
    let locale = NSLocale::localeWithLocaleIdentifier(&NSString::from_str(tag));
    // SAFETY: plain initializer and property read.
    match unsafe { SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale) } {
        None => "no recognizer",
        Some(r) if unsafe { r.supportsOnDeviceRecognition() } => "on-device yes",
        Some(_) => "on-device no",
    }
}

fn main() {
    for language in winny::listen::listener::on_device_languages() {
        let state = if language.ready {
            "ready"
        } else {
            "not downloaded"
        };
        println!(
            "{:<8} {:<30} {:<15} {}",
            language.tag,
            language.name,
            state,
            on_device(&language.tag)
        );
    }
    let first = NSLocale::preferredLanguages()
        .firstObject()
        .unwrap()
        .to_string();
    println!("system default {first}: {}", on_device(&first));
}
