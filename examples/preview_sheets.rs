//! Shows one reply design on screen, for a visual check.
//!
//! `cargo run --example preview_sheets -- <design> [listening|paused]` keeps the
//! bubble up for a few seconds. Designs: standard, headline, figure, banner,
//! quote, code.

#[cfg(target_os = "macos")]
fn main() {
    use block2::RcBlock;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::NSTimer;
    use winny::core::presentation::{Design, Tone, Width};
    use winny::core::view::{
        Button, Format, Hud, Icon, Renderer, Sheet, Turn, UiAction, ViewModel,
    };
    use winny::macos::render::MacRenderer;

    let args: Vec<String> = std::env::args().collect();
    let which = args.get(1).map_or("standard", String::as_str);
    let turn = match args.get(2).map(String::as_str) {
        Some("listening") => Some(Turn::Listening),
        Some("paused") => Some(Turn::Paused),
        _ => None,
    };
    let (design, heading, lead, body, tone, width) = match which {
        "headline" => (
            Design::Headline,
            "Calendar",
            Some("Your meeting moved to Thursday at 3 PM."),
            "Anna sent the update this morning. The room stays the same.",
            Tone::Neutral,
            Width::Regular,
        ),
        "figure" => (
            Design::Figure,
            "Paris",
            Some("21 °C"),
            "Sunny, light wind from the west.",
            Tone::Neutral,
            Width::Compact,
        ),
        "banner" => (
            Design::Banner,
            "",
            None,
            "Spotify is paused.",
            Tone::Success,
            Width::Regular,
        ),
        "quote" => (
            Design::Quote,
            "Translation",
            None,
            "Le temps est le meilleur des maîtres, mais il tue tous ses élèves.",
            Tone::Neutral,
            Width::Regular,
        ),
        "list" => (
            Design::Standard,
            "",
            None,
            "To free space on your Mac, **start with Downloads**: it is usually the biggest.\n\n\
             1. Open Finder and go to `~/Downloads`.\n\
             2. Sort by size with View › Show View Options.\n\
             3. Delete what you no longer need, then empty the Trash.\n\n\
             Large leftovers often hide in:\n\n\
             - old disk images (`.dmg`)\n\
             - Xcode simulators\n\
             - iOS backups",
            Tone::Neutral,
            Width::Regular,
        ),
        "code" => (
            Design::Standard,
            "",
            None,
            "List the files, newest first:\n\n```sh\nfind ~/Programming -name \"*.rs\" -newer Cargo.toml\n```",
            Tone::Neutral,
            Width::Wide,
        ),
        _ => (
            Design::Standard,
            "",
            None,
            "Rust's ownership rules let the compiler free memory without a garbage \
             collector. Each value has one owner.",
            Tone::Neutral,
            Width::Regular,
        ),
    };
    let code_buttons = if which == "code" {
        vec![(
            0,
            Button {
                label: "Copy".into(),
                accessibility_label: "Copy this code".into(),
                action: UiAction::Copy("ls -lt".into()),
            },
        )]
    } else {
        Vec::new()
    };
    let model = ViewModel {
        hud: Some(Hud {
            icon: Icon::Reply,
            caption: None,
            accessibility_label: "preview".into(),
        }),
        sheet: Some(Sheet {
            heading: heading.into(),
            context: None,
            body: body.into(),
            format: Format::Markdown,
            tone,
            width,
            code_buttons,
            buttons: Vec::new(),
            turn,
            turn_label: None,
            accept_state: winny::core::view::AcceptState::KeyReady,
            design,
            lead: lead.map(String::from),
        }),
    };

    let mtm = MainThreadMarker::new().expect("main thread");
    // With a path, draw the bubble into a PNG instead: glass does not draw
    // off-screen, so a plain window color stands behind it.
    if let Some(path) = args.get(3) {
        use objc2_app_kit::{NSBitmapImageFileType, NSBox, NSBoxType, NSColor, NSTitlePosition};
        use objc2_foundation::{NSDictionary, NSSize};
        let (bubble, _buttons) =
            winny::macos::sheet::view(mtm, model.sheet.as_ref().unwrap(), |_| {});
        let size = bubble.frame().size;
        let backdrop = NSBox::initWithFrame(
            NSBox::alloc(mtm),
            objc2_foundation::NSRect::new(objc2_foundation::NSPoint::new(0.0, 0.0), size),
        );
        backdrop.setBoxType(NSBoxType::Custom);
        backdrop.setTitlePosition(NSTitlePosition::NoTitle);
        backdrop.setBorderWidth(0.0);
        backdrop.setContentViewMargins(NSSize::new(0.0, 0.0));
        backdrop.setFillColor(&NSColor::windowBackgroundColor());
        let glass = bubble
            .downcast::<objc2_app_kit::NSGlassEffectView>()
            .unwrap();
        let content = glass.contentView().unwrap();
        glass.setContentView(None);
        backdrop.setContentView(Some(&content));
        let bounds = backdrop.bounds();
        let rep = backdrop
            .bitmapImageRepForCachingDisplayInRect(bounds)
            .unwrap();
        backdrop.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
        let data = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        }
        .unwrap();
        std::fs::write(path, data.to_vec()).unwrap();
        return;
    }
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let mut renderer = MacRenderer::new(mtm, |_| {});
    renderer.render(&model);
    let quit = RcBlock::new(move |_| std::process::exit(0));
    // SAFETY: the block runs on this thread's run loop, which is the main one.
    let _timer =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(4.0, false, &quit) };
    app.run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
