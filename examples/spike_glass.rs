//! Spike for issue #3: a Liquid Glass panel drawn from a shared view model.
//!
//! Run `cargo run --example spike_glass` and drag windows behind the panel.
//! Toggle light/dark mode and Reduce Transparency; the panel redraws every 2 s.
//! Quit with Ctrl+C.

#[cfg(target_os = "macos")]
fn main() {
    use std::cell::{Cell, RefCell};

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::NSTimer;
    use winny::core::view::{Hud, Icon, Renderer, ViewModel};
    use winny::macos::render::MacRenderer;

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let renderer = RefCell::new(MacRenderer::new(mtm, |_| {}));
    let odd = Cell::new(false);
    let draw = move || {
        // Alternating the caption forces a redraw, which picks up new settings.
        odd.set(!odd.get());
        let dot = if odd.get() { "." } else { "" };
        renderer.borrow_mut().render(&ViewModel {
            hud: Some(Hud {
                icon: Icon::Speaker { arcs: 3 },
                caption: Some(format!("Liquid Glass from Rust{dot}")),
                accessibility_label: "winny".into(),
            }),
            sheet: None,
        });
    };
    draw();
    let tick = RcBlock::new(move |_| draw());
    // SAFETY: the block runs on this thread's run loop, which is the main one.
    let _timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(2.0, true, &tick) };
    app.run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
