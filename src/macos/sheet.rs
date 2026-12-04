//! Lays out a [`Sheet`]: heading, scrollable text and word-labelled buttons.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSColor, NSFont, NSScrollView, NSScrollerStyle, NSTextField, NSView,
};
use objc2_foundation::{NSPoint, NSSize, NSString};

use super::button::{ActionButton, button};
use super::glass;
use super::render::rect;
use super::rich;
use crate::core::view::{Button, Format, Sheet, UiAction};

const WIDTH: f64 = 340.0;
const PADDING: f64 = 12.0;
const SPACING: f64 = 8.0;
/// Longer text scrolls.
const MAX_BODY: f64 = 260.0;
const MAX_CONTEXT: f64 = 80.0;
const SCROLLER: f64 = 16.0;
/// The narrowest and widest a button gets.
const BUTTON_WIDTH: f64 = 76.0;
const MAX_BUTTON: f64 = 120.0;
const BUTTON_HEIGHT: f64 = 24.0;
const RADIUS: f64 = 18.0;

pub fn view(
    mtm: MainThreadMarker,
    sheet: &Sheet,
    on_action: fn(UiAction),
) -> (Retained<NSView>, Vec<ActionButton>) {
    let width = WIDTH - 2.0 * PADDING;

    let heading =
        (!sheet.heading.is_empty()).then(|| label(mtm, &sheet.heading, Style::Heading, width));
    let context = sheet
        .context
        .as_deref()
        .map(|text| plain(mtm, text, width, MAX_CONTEXT));
    // Filled while the body is built, which may happen twice.
    let code_buttons = RefCell::new(Vec::new());
    let body = match sheet.format {
        Format::Plain => plain(mtm, &sheet.body, width, MAX_BODY),
        Format::Markdown => scrolling(mtm, MAX_BODY, width, |width| {
            code_buttons.borrow_mut().clear();
            rich::view(mtm, &sheet.body, width, &mut |block| {
                sheet
                    .code_buttons
                    .iter()
                    .filter(|(at, _)| *at == block)
                    .map(|(_, spec)| {
                        let made = made_button(mtm, spec, on_action);
                        let view = Retained::into_super(Retained::into_super(made.view.clone()));
                        code_buttons.borrow_mut().push(made);
                        view
                    })
                    .collect()
            })
        }),
        Format::Exact => {
            // A left-to-right override on each line stops bidirectional text
            // from reordering what is shown.
            let ordered: Vec<String> = sheet
                .body
                .split('\n')
                .map(|line| format!("\u{202D}{line}"))
                .collect();
            let ordered = ordered.join("\n");
            scrolling(mtm, MAX_BODY, width, |width| {
                Retained::into_super(Retained::into_super(label(
                    mtm,
                    &ordered,
                    Style::Fixed,
                    width,
                )))
            })
        }
    };

    let heading_height = heading
        .as_ref()
        .map_or(0.0, |h| h.frame().size.height + SPACING);
    let body_height = body.frame().size.height;
    let context_height = context
        .as_ref()
        .map_or(0.0, |c| c.frame().size.height + SPACING);
    let height =
        PADDING + heading_height + context_height + body_height + SPACING + BUTTON_HEIGHT + PADDING;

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
    if let Some(heading) = &heading {
        heading.setFrameOrigin(NSPoint::new(PADDING, y));
        content.addSubview(heading);
    }

    let mut buttons = code_buttons.into_inner();
    let mut x = WIDTH - PADDING;
    for spec in sheet.buttons.iter().rev() {
        let made = made_button(mtm, spec, on_action);
        x -= made.view.frame().size.width;
        made.view.setFrameOrigin(NSPoint::new(x, PADDING));
        content.addSubview(&made.view);
        buttons.push(made);
        x -= SPACING;
    }

    (glass::background(mtm, &content, RADIUS), buttons)
}

/// A button as wide as its words need.
fn made_button(mtm: MainThreadMarker, spec: &Button, on_action: fn(UiAction)) -> ActionButton {
    let action = spec.action.clone();
    let made = button(
        mtm,
        &spec.label,
        rect(0.0, 0.0, BUTTON_WIDTH, BUTTON_HEIGHT),
        move || on_action(action.clone()),
    );
    made.view.sizeToFit();
    let width = made.view.frame().size.width.clamp(BUTTON_WIDTH, MAX_BUTTON);
    made.view.setFrameSize(NSSize::new(width, BUTTON_HEIGHT));
    // Only the button that runs something is tinted.
    if matches!(spec.action, UiAction::Accept(_)) {
        made.view.setBezelColor(Some(&NSColor::systemBlueColor()));
    }
    made.view
        .setAccessibilityLabel(Some(&NSString::from_str(&spec.accessibility_label)));
    made
}

fn plain(mtm: MainThreadMarker, text: &str, width: f64, max: f64) -> Retained<NSScrollView> {
    scrolling(mtm, max, width, |width| {
        Retained::into_super(Retained::into_super(label(mtm, text, Style::Plain, width)))
    })
}

/// A scroll area at most `max` points tall, showing the start of a document
/// that `build` lays out for a given width.
fn scrolling(
    mtm: MainThreadMarker,
    max: f64,
    width: f64,
    build: impl Fn(f64) -> Retained<NSView>,
) -> Retained<NSScrollView> {
    let mut document = build(width);
    let height = document.frame().size.height;
    let visible = height.min(max);
    let scroll =
        NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, 0.0, width, visible));
    scroll.setDrawsBackground(false);
    if height > visible {
        scroll.setHasVerticalScroller(true);
        // A scroller that hides could let the end of a command go unnoticed.
        scroll.setScrollerStyle(NSScrollerStyle::Legacy);
        scroll.setAutohidesScrollers(false);
        document = build(width - SCROLLER);
    }
    // Every document is a flipped view, so the scroll view opens at its start.
    scroll.setDocumentView(Some(&document));
    scroll
}

#[derive(Clone, Copy)]
enum Style {
    Plain,
    /// A quiet title above the text it introduces.
    Heading,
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
        Style::Heading => NSFont::boldSystemFontOfSize(NSFont::smallSystemFontSize()),
        Style::Fixed => NSFont::monospacedSystemFontOfSize_weight(size, regular),
    };
    field.setFont(Some(&font));
    let color = match style {
        Style::Heading => NSColor::secondaryLabelColor(),
        Style::Plain | Style::Fixed => NSColor::labelColor(),
    };
    field.setTextColor(Some(&color));
    // Selecting text would need keyboard focus; the Copy button replaces it.
    field.setSelectable(false);
    let fitted = field.sizeThatFits(NSSize::new(width, f64::MAX));
    field.setFrameSize(NSSize::new(width, fitted.height));
    field
}
