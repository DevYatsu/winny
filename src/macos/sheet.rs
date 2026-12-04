//! Lays out a [`Sheet`]: heading, scrollable text and word-labelled buttons.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSColor, NSControlSize, NSFont, NSScrollView, NSScrollerStyle, NSTextField,
    NSView,
};
use objc2_foundation::{NSPoint, NSSize, NSString};

use super::button::{ActionButton, button};
use super::glass;
use super::render::rect;
use crate::core::view::{Sheet, UiAction};

const WIDTH: f64 = 380.0;
const PADDING: f64 = 20.0;
const SPACING: f64 = 10.0;
/// Longer text scrolls.
const MAX_BODY: f64 = 320.0;
const MAX_CONTEXT: f64 = 140.0;
const SCROLLER: f64 = 16.0;
const BUTTON_WIDTH: f64 = 104.0;
const BUTTON_HEIGHT: f64 = 32.0;
const RADIUS: f64 = 26.0;

pub fn view(
    mtm: MainThreadMarker,
    sheet: &Sheet,
    on_action: fn(UiAction),
) -> (Retained<NSView>, Vec<ActionButton>) {
    let width = WIDTH - 2.0 * PADDING;

    let heading = label(mtm, &sheet.heading, Style::Bold, width);
    let context = sheet
        .context
        .as_deref()
        .map(|text| scrolling(mtm, label(mtm, text, Style::Plain, width), MAX_CONTEXT));
    let body = if sheet.exact {
        // A left-to-right override on each line stops bidirectional text from
        // reordering what is shown.
        let ordered: Vec<String> = sheet
            .body
            .split('\n')
            .map(|line| format!("\u{202D}{line}"))
            .collect();
        label(mtm, &ordered.join("\n"), Style::Fixed, width)
    } else {
        label(mtm, &sheet.body, Style::Plain, width)
    };
    let body = scrolling(mtm, body, MAX_BODY);

    let heading_height = heading.frame().size.height;
    let body_height = body.frame().size.height;
    let context_height = context
        .as_ref()
        .map_or(0.0, |c| c.frame().size.height + SPACING);
    let height = PADDING
        + heading_height
        + SPACING
        + context_height
        + body_height
        + SPACING
        + BUTTON_HEIGHT
        + PADDING;

    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, height));

    // AppKit's origin is at the bottom: lay out from the buttons upwards.
    let mut y = PADDING + BUTTON_HEIGHT + SPACING;
    body.setFrameOrigin(NSPoint::new(PADDING, y));
    content.addSubview(&body);
    y += body_height + SPACING;
    if let Some(context) = &context {
        context.setFrameOrigin(NSPoint::new(PADDING, y));
        content.addSubview(context);
        y += context_height;
    }
    heading.setFrameOrigin(NSPoint::new(PADDING, y));
    content.addSubview(&heading);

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
        made.view.setControlSize(NSControlSize::Large);
        // Only the button that runs something is tinted.
        if matches!(spec.action, UiAction::Accept(_)) {
            made.view.setBezelColor(Some(&NSColor::systemBlueColor()));
        }
        made.view
            .setAccessibilityLabel(Some(&NSString::from_str(spec.accessibility_label)));
        content.addSubview(&made.view);
        buttons.push(made);
        x -= SPACING;
    }

    (glass::background(mtm, &content, RADIUS), buttons)
}

/// A scroll area showing the start of `text`, at most `max` points tall.
fn scrolling(
    mtm: MainThreadMarker,
    text: Retained<NSTextField>,
    max: f64,
) -> Retained<NSScrollView> {
    let size = text.frame().size;
    let visible = size.height.min(max);
    let scroll = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        rect(0.0, 0.0, size.width, visible),
    );
    scroll.setDrawsBackground(false);
    if size.height > visible {
        scroll.setHasVerticalScroller(true);
        // A scroller that hides could let the end of a command go unnoticed.
        scroll.setScrollerStyle(NSScrollerStyle::Legacy);
        scroll.setAutohidesScrollers(false);
        let narrow = size.width - SCROLLER;
        let fitted = text.sizeThatFits(NSSize::new(narrow, f64::MAX));
        text.setFrameSize(NSSize::new(narrow, fitted.height));
    }
    // A text field is a flipped view, so the scroll view opens at its start.
    scroll.setDocumentView(Some(&text));
    scroll
}

#[derive(Clone, Copy)]
enum Style {
    Plain,
    Bold,
    Fixed,
}

/// Wrapping text sized to its content.
fn label(mtm: MainThreadMarker, text: &str, style: Style, width: f64) -> Retained<NSTextField> {
    let field = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    let size = NSFont::systemFontSize();
    // SAFETY: reading an immutable AppKit constant.
    let regular = unsafe { objc2_app_kit::NSFontWeightRegular };
    let font = match style {
        Style::Plain => NSFont::systemFontOfSize(size),
        Style::Bold => NSFont::boldSystemFontOfSize(size),
        Style::Fixed => NSFont::monospacedSystemFontOfSize_weight(size, regular),
    };
    field.setFont(Some(&font));
    field.setTextColor(Some(&NSColor::labelColor()));
    // Selecting text would need keyboard focus; the Copy button replaces it.
    field.setSelectable(false);
    let fitted = field.sizeThatFits(NSSize::new(width, f64::MAX));
    field.setFrameSize(NSSize::new(width, fitted.height));
    field
}
