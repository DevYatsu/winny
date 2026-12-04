//! The panel background: Liquid Glass, or solid under Reduce Transparency.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBox, NSBoxType, NSColor, NSGlassEffectView, NSTitlePosition, NSView, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

/// Wraps `content` in a rounded background of the same size.
pub fn background(mtm: MainThreadMarker, content: &NSView, radius: f64) -> Retained<NSView> {
    let size = content.frame().size;
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), size);
    if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency() {
        let solid = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
        solid.setBoxType(NSBoxType::Custom);
        solid.setTitlePosition(NSTitlePosition::NoTitle);
        solid.setContentViewMargins(NSSize::new(0.0, 0.0));
        solid.setCornerRadius(radius);
        solid.setBorderWidth(1.0);
        solid.setBorderColor(&NSColor::separatorColor());
        // A dynamic system color follows light and dark mode.
        solid.setFillColor(&NSColor::windowBackgroundColor());
        solid.setContentView(Some(content));
        Retained::into_super(solid)
    } else {
        let glass = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
        glass.setCornerRadius(radius);
        glass.setContentView(Some(content));
        Retained::into_super(glass)
    }
}
