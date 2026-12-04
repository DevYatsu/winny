//! Process entry point on macOS.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

/// Runs winny as an accessory app until the process is terminated.
pub fn run() {
    let mtm = MainThreadMarker::new().expect("run() must be called on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    // `LSUIElement` covers the bundled app. This call also covers `cargo run`.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.run();
}
