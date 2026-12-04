//! Lays out a [`Sheet`]: heading, scrollable text and word-labelled buttons.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAccessibility, NSColor, NSFont, NSScrollView, NSTextField, NSView};
use objc2_foundation::{NSPoint, NSSize, NSString};

use super::button::{ActionButton, button};
use super::glass;
use super::render::rect;
use crate::core::view::{Sheet, UiAction};

const WIDTH: f64 = 380.0;
const PADDING: f64 = 16.0;
const SPACING: f64 = 10.0;
/// Longer text scrolls.
const MAX_BODY: f64 = 320.0;
const BUTTON_WIDTH: f64 = 90.0;
const BUTTON_HEIGHT: f64 = 32.0;
const RADIUS: f64 = 18.0;

pub fn view(
    mtm: MainThreadMarker,
    sheet: &Sheet,
    on_action: fn(UiAction),
) -> (Retained<NSView>, Vec<ActionButton>) {
    let width = WIDTH - 2.0 * PADDING;

    let heading = label(mtm, &sheet.heading, true, width);
    let body = label(mtm, &sheet.body, false, width);
    let body_height = body.frame().size.height;
    let visible = body_height.min(MAX_BODY);
    let heading_height = heading.frame().size.height;
    let height = PADDING + heading_height + SPACING + visible + SPACING + BUTTON_HEIGHT + PADDING;

    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, height));

    heading.setFrameOrigin(NSPoint::new(PADDING, height - PADDING - heading_height));
    content.addSubview(&heading);

    let scroll = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        rect(PADDING, PADDING + BUTTON_HEIGHT + SPACING, width, visible),
    );
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(body_height > visible);
    scroll.setDocumentView(Some(&body));
    content.addSubview(&scroll);
    // AppKit's origin is at the bottom, so start at the top of long text.
    body.scrollPoint(NSPoint::new(0.0, body_height));

    let mut buttons = Vec::new();
    let mut x = WIDTH - PADDING;
    for spec in sheet.buttons.iter().rev() {
        x -= BUTTON_WIDTH;
        let action = spec.action.clone();
        let made = button(
            mtm,
            spec.label,
            rect(x, PADDING - 4.0, BUTTON_WIDTH, BUTTON_HEIGHT),
            move || on_action(action.clone()),
        );
        made.view
            .setAccessibilityLabel(Some(&NSString::from_str(spec.accessibility_label)));
        content.addSubview(&made.view);
        buttons.push(made);
        x -= SPACING;
    }

    (glass::background(mtm, &content, RADIUS), buttons)
}

/// Wrapping text sized to its content.
fn label(mtm: MainThreadMarker, text: &str, bold: bool, width: f64) -> Retained<NSTextField> {
    let field = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    let size = NSFont::systemFontSize();
    let font = if bold {
        NSFont::boldSystemFontOfSize(size)
    } else {
        NSFont::systemFontOfSize(size)
    };
    field.setFont(Some(&font));
    field.setTextColor(Some(&NSColor::labelColor()));
    // Selecting text would need keyboard focus; the Copy button replaces it.
    field.setSelectable(false);
    let fitted = field.sizeThatFits(NSSize::new(width, f64::MAX));
    field.setFrameSize(NSSize::new(width, fitted.height));
    field
}
