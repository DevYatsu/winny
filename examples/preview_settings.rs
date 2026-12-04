//! Draws the settings window into a PNG, for a visual check.
//!
//! `cargo run --example preview_settings -- <settings|welcome> <out.png> [error text]`

#[cfg(target_os = "macos")]
fn main() {
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBox, NSBoxType, NSColor, NSTitlePosition, NSWindowOrderingMode,
    };
    use objc2_foundation::NSDictionary;
    use winny::macos::settings_window::{self, Purpose};

    let args: Vec<String> = std::env::args().collect();
    let purpose = match args.get(1).map(String::as_str) {
        Some("welcome") => Purpose::Welcome,
        _ => Purpose::Settings,
    };
    let mtm = MainThreadMarker::new().expect("main thread");
    let window = settings_window::preview(mtm, purpose, args.get(3).map_or("", String::as_str));
    let view = window.contentView().expect("content");
    let bounds = view.bounds();
    // Off-screen, nothing paints the window background behind the controls.
    let backdrop = NSBox::initWithFrame(NSBox::alloc(mtm), bounds);
    backdrop.setBoxType(NSBoxType::Custom);
    backdrop.setTitlePosition(NSTitlePosition::NoTitle);
    backdrop.setBorderWidth(0.0);
    backdrop.setFillColor(&NSColor::windowBackgroundColor());
    view.addSubview_positioned_relativeTo(&backdrop, NSWindowOrderingMode::Below, None);
    let rep = view
        .bitmapImageRepForCachingDisplayInRect(bounds)
        .expect("bitmap");
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    // SAFETY: an empty dictionary is a valid property list.
    let data = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .expect("png");
    std::fs::write(&args[2], data.to_vec()).expect("write");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
