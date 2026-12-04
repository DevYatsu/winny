//! Lays out a [`Sheet`]: heading, scrollable text and word-labelled buttons.

use std::cell::RefCell;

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
use super::rich;
use crate::core::presentation::{Tone, Width};
use crate::core::view::{Button, Format, Sheet, UiAction};

const COMPACT: f64 = 260.0;
const REGULAR: f64 = 340.0;
const WIDE: f64 = 480.0;
const PADDING: f64 = 12.0;
const SPACING: f64 = 8.0;
/// Between two buttons of a row.
const BUTTON_GAP: f64 = 5.0;
/// Between two rows of buttons.
const ROW_GAP: f64 = 4.0;
/// Longer text scrolls.
const MAX_BODY: f64 = 260.0;
const MAX_CONTEXT: f64 = 80.0;
const SCROLLER: f64 = 16.0;
/// The narrowest and widest a button gets.
const BUTTON_WIDTH: f64 = 52.0;
const MAX_BUTTON: f64 = 190.0;
const BUTTON_HEIGHT: f64 = 20.0;
const RADIUS: f64 = 18.0;

pub fn view(
    mtm: MainThreadMarker,
    sheet: &Sheet,
    on_action: fn(UiAction),
) -> (Retained<NSView>, Vec<ActionButton>) {
    let full = match sheet.width {
        Width::Compact => COMPACT,
        Width::Regular => REGULAR,
        Width::Wide => WIDE,
    };
    let width = full - 2.0 * PADDING;

    let heading = (!sheet.heading.is_empty()).then(|| {
        let field = label(mtm, &sheet.heading, Style::Heading, width);
        // The heading's mark already differs by shape; color only supports it.
        let color = match sheet.tone {
            Tone::Neutral => NSColor::secondaryLabelColor(),
            Tone::Success => NSColor::systemGreenColor(),
            Tone::Warning => NSColor::systemOrangeColor(),
            Tone::Failure => NSColor::systemRedColor(),
        };
        field.setTextColor(Some(&color));
        field
    });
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

    // Buttons fill rows from the right, in the order given.
    let mut rows: Vec<Vec<ActionButton>> = vec![Vec::new()];
    let mut used = 0.0;
    for spec in &sheet.buttons {
        let made = made_button(mtm, spec, on_action);
        let wide = made.view.frame().size.width;
        if used > 0.0 && used + BUTTON_GAP + wide > width {
            rows.push(Vec::new());
            used = 0.0;
        }
        used += wide + if used > 0.0 { BUTTON_GAP } else { 0.0 };
        if let Some(row) = rows.last_mut() {
            row.push(made);
        }
    }
    let footer_height = rows.len() as f64 * (BUTTON_HEIGHT + ROW_GAP) - ROW_GAP;

    let heading_height = heading
        .as_ref()
        .map_or(0.0, |h| h.frame().size.height + SPACING);
    let body_height = body.frame().size.height;
    let context_height = context
        .as_ref()
        .map_or(0.0, |c| c.frame().size.height + SPACING);
    let height =
        PADDING + heading_height + context_height + body_height + SPACING + footer_height + PADDING;

    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, full, height));

    // AppKit's origin is at the bottom: lay out from the buttons upwards.
    let mut y = PADDING + footer_height + SPACING;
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
    let mut bottom = PADDING;
    for row in rows.into_iter().rev() {
        let mut x = full - PADDING;
        for made in row.into_iter().rev() {
            x -= made.view.frame().size.width;
            made.view.setFrameOrigin(NSPoint::new(x, bottom));
            content.addSubview(&made.view);
            buttons.push(made);
            x -= BUTTON_GAP;
        }
        bottom += BUTTON_HEIGHT + ROW_GAP;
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
    // Small controls keep a row of actions quiet.
    made.view.setControlSize(NSControlSize::Small);
    made.view.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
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
