//! Measurement for issue #16: memory with the HUD, bubble and approval card.
//!
//! `cargo run --release --example measure_ui` shows each panel on screen for a
//! moment, runs ten more cycles, and prints `footprint` after each stage.
//! It does not load audio, speech or networking.

#[cfg(target_os = "macos")]
fn main() {
    use std::cell::Cell;
    use std::process::Command;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::NSTimer;
    use std::cell::RefCell;
    use winny::core::session::StepId;
    use winny::core::view::{Button, Format, Hud, Icon, Renderer, Sheet, UiAction, ViewModel};
    use winny::macos::render::MacRenderer;

    fn view(icon: Icon, accept: Option<bool>) -> ViewModel {
        ViewModel {
            hud: Some(Hud {
                icon,
                caption: None,
                accessibility_label: "measurement".into(),
            }),
            sheet: accept.map(|card| Sheet {
                heading: "Measurement".into(),
                context: None,
                body: "echo measurement ".repeat(20),
                tone: Default::default(),
                width: Default::default(),
                format: if card {
                    Format::Exact
                } else {
                    Format::Markdown
                },
                code_buttons: Vec::new(),
                buttons: vec![Button {
                    label: if card { "Accept" } else { "Copy" }.into(),
                    accessibility_label: "measurement".into(),
                    action: if card {
                        UiAction::Accept(StepId(1))
                    } else {
                        UiAction::Copy("measurement".into())
                    },
                }],
                turn: None,
                turn_label: None,
                accept_state: winny::core::view::AcceptState::KeyReady,
                design: Default::default(),
                lead: None,
            }),
        }
    }

    fn footprint(stage: &str) {
        let pid = std::process::id().to_string();
        let out = Command::new("footprint").args(["-p", &pid]).output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        let line = text.ok().and_then(|t| {
            t.lines()
                .find(|l| l.contains("Footprint:"))
                .map(String::from)
        });
        println!("{stage}: {}", line.unwrap_or_else(|| "unavailable".into()));
    }

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let renderer = RefCell::new(MacRenderer::new(mtm, |_| {}));
    let tick = Cell::new(0u32);
    let stages = [
        ("HUD", view(Icon::Voice { level: 6 }, None)),
        ("HUD and bubble", view(Icon::Reply, Some(false))),
        ("HUD and approval card", view(Icon::Approval, Some(true))),
        ("hidden again", ViewModel::default()),
    ];
    let step = RcBlock::new(move |_| {
        let i = tick.replace(tick.get() + 1) as usize;
        // Even ticks draw, odd ticks measure once the frame is on screen.
        let (n, measuring) = (i / 2, i % 2 == 1);
        if i == 0 {
            footprint("before any panel");
        }
        if n < stages.len() {
            if measuring {
                footprint(stages[n].0);
            } else {
                renderer.borrow_mut().render(&stages[n].1);
            }
        } else if n < stages.len() + 40 {
            // Ten cycles through the four stages.
            renderer.borrow_mut().render(&stages[i % 4].1);
        } else {
            renderer.borrow_mut().render(&ViewModel::default());
            if n > stages.len() + 42 {
                footprint("after ten more cycles, hidden");
                std::process::exit(0);
            }
        }
    });
    // SAFETY: the block runs on this thread's run loop, which is the main one.
    let _timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.5, true, &step) };
    app.run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
