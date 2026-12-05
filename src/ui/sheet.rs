//! Lays out a [`Sheet`]: heading, scrollable text and word-labelled buttons.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSBox, NSBoxType, NSColor, NSControlSize, NSFont, NSImage,
    NSImageSymbolConfiguration, NSImageView, NSLineBreakMode, NSScreen, NSScrollView,
    NSScrollerStyle, NSTextField, NSTitlePosition, NSView,
};
use objc2_foundation::{NSNumber, NSPoint, NSSize, NSString, ns_string};
use objc2_quartz_core::{CABasicAnimation, CAMediaTiming};

use super::button::{ActionButton, button};
use super::glass;
use super::glyph::reduce_motion;
use super::presentation::{Design, Tone, Width};
use super::render::rect;
use super::rich;
use super::view::{AcceptState, Button, Format, Sheet, Turn, UiAction};

const COMPACT: f64 = 260.0;
const REGULAR: f64 = 340.0;
const WIDE: f64 = 480.0;
const PADDING: f64 = 14.0;
const SPACING: f64 = 8.0;
/// Between two buttons of a row.
const BUTTON_GAP: f64 = 5.0;
/// Between two rows of buttons.
const ROW_GAP: f64 = 4.0;
/// The text grows with its content up to this share of the screen's height,
/// and no further than `MAX_BODY`; beyond that it scrolls.
const SCREEN_SHARE: f64 = 0.62;
const MAX_BODY: f64 = 720.0;
const MIN_BODY: f64 = 260.0;
const SCROLLER: f64 = 16.0;
const CODE_PADDING: f64 = 8.0;
const CODE_RADIUS: f64 = 8.0;
const DIVIDER_GAP: f64 = 10.0;
const UNTRUSTED_PREFIX: &str = "Untrusted content was read in this session";

define_class!(
    // SAFETY: NSView allows subclassing, and the class has no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnySheetColumn"]
    #[ivars = ()]
    struct SheetColumn;

    impl SheetColumn {
        // Lays out from the top, so a scroll view opens at the start.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);
/// The narrowest and widest a button gets.
const BUTTON_WIDTH: f64 = 52.0;
const MAX_BUTTON: f64 = 190.0;
const BUTTON_HEIGHT: f64 = 20.0;
const RADIUS: f64 = 18.0;
/// The bar beside a banner or quote, and the room it takes.
const BAR: f64 = 3.0;
const BAR_GAP: f64 = 10.0;
const TONE_SYMBOL: f64 = 14.0;
/// Text sizes of a headline and a figure.
const LEAD_POINTS: f64 = 17.0;
const FIGURE_POINTS: f64 = 34.0;
/// The "your turn" row: a symbol, then words.
const TURN_HEIGHT: f64 = 16.0;
const TURN_SYMBOL: f64 = 12.0;
/// Slow enough to read as breathing, not as an alert.
const BREATH_SECONDS: f64 = 0.9;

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
    let max_body = tallest_body(mtm);

    // A banner or quote draws a bar on its left and indents its text.
    let barred = matches!(sheet.design, Design::Banner | Design::Quote);
    let indent = if barred { BAR + BAR_GAP } else { 0.0 };
    let width = width - indent;
    let tone_color = match sheet.tone {
        Tone::Neutral => NSColor::systemBlueColor(),
        Tone::Success => NSColor::systemGreenColor(),
        Tone::Warning => NSColor::systemOrangeColor(),
        Tone::Failure => NSColor::systemRedColor(),
    };

    let banner = sheet.design == Design::Banner;
    let heading_text = match (banner, sheet.heading.is_empty(), sheet.tone) {
        (true, true, Tone::Neutral) => "Note",
        (true, true, Tone::Success) => "Done",
        (true, true, Tone::Warning) => "Warning",
        (true, true, Tone::Failure) => "Failed",
        _ => sheet.heading.as_str(),
    };
    let close_space = 22.0;
    let heading = (!heading_text.is_empty()).then(|| {
        let symbol = if banner { TONE_SYMBOL + 4.0 } else { 0.0 };
        let field = label(
            mtm,
            heading_text,
            Style::Heading,
            (width - symbol - close_space).max(60.0),
        );
        // The heading's mark already differs by shape; color only supports it.
        let color = match (banner, sheet.tone) {
            (false, Tone::Neutral) => NSColor::secondaryLabelColor(),
            _ => tone_color.clone(),
        };
        field.setTextColor(Some(&color));
        if !banner {
            return Retained::into_super(Retained::into_super(field));
        }
        let name = match sheet.tone {
            Tone::Neutral => "info.circle.fill",
            Tone::Success => "checkmark.circle.fill",
            Tone::Warning => "exclamationmark.triangle.fill",
            Tone::Failure => "xmark.octagon.fill",
        };
        let height = field.frame().size.height.max(TONE_SYMBOL);
        let row = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, width, height));
        let image = symbol_view(mtm, name, TONE_SYMBOL, &tone_color);
        image.setFrame(rect(
            0.0,
            (height - TONE_SYMBOL) / 2.0,
            TONE_SYMBOL,
            TONE_SYMBOL,
        ));
        field.setFrameOrigin(NSPoint::new(
            symbol,
            (height - field.frame().size.height) / 2.0,
        ));
        row.addSubview(&image);
        row.addSubview(&field);
        row
    });
    let lead = sheet.lead.as_deref().map(|text| {
        let style = match sheet.design {
            Design::Figure => Style::Figure,
            _ => Style::Lead,
        };
        label(mtm, text, style, width)
    });
    let (warning_text, extra_context) =
        sheet.context.as_deref().map_or((None, None), split_context);
    let warning = warning_text.map(|text| {
        let field = label(mtm, text, Style::Warning, width);
        Retained::into_super(Retained::into_super(field))
    });
    // Filled while the body is built, which may happen twice.
    let code_buttons = RefCell::new(Vec::new());
    // A figure may be its value alone.
    let has_body = !(sheet.lead.is_some() && sheet.body.trim().is_empty());
    let body = scrolling(mtm, max_body, width, |width| {
        let main = match sheet.format {
            Format::Plain => Retained::into_super(Retained::into_super(label(
                mtm,
                &sheet.body,
                Style::Plain,
                width,
            ))),
            Format::Markdown => {
                code_buttons.borrow_mut().clear();
                rich::view(mtm, &sheet.body, width, &mut |block| {
                    sheet
                        .code_buttons
                        .iter()
                        .filter(|(at, _)| *at == block)
                        .map(|(_, spec)| {
                            let made = made_button(mtm, spec, AcceptState::KeyReady, on_action);
                            // A borderless button keeps the corner of the code quiet.
                            made.view.setBordered(false);
                            let view =
                                Retained::into_super(Retained::into_super(made.view.clone()));
                            code_buttons.borrow_mut().push(made);
                            view
                        })
                        .collect()
                })
            }
            Format::Exact => exact_box(mtm, &sheet.body, width),
        };
        match extra_context {
            Some(ctx) => stack_with_context(mtm, main, ctx, width),
            None => main,
        }
    });

    // Buttons fill rows from the right, in the order given.
    let mut rows: Vec<Vec<ActionButton>> = vec![Vec::new()];
    let mut used = 0.0;
    for spec in &sheet.buttons {
        let made = made_button(mtm, spec, sheet.accept_state, on_action);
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
    rows.retain(|row| !row.is_empty());
    // Without buttons the text ends the sheet, with no empty strip below.
    let footer_height = if rows.is_empty() {
        0.0
    } else {
        rows.len() as f64 * (BUTTON_HEIGHT + ROW_GAP) - ROW_GAP + SPACING
    };
    let turn = sheet
        .turn
        .map(|turn| turn_row(mtm, turn, sheet.turn_label.as_deref(), width));
    let turn_height = turn.as_ref().map_or(0.0, |_| TURN_HEIGHT + SPACING);

    // The text column, top to bottom, each part with the gap that follows it.
    let mut column: Vec<(Retained<NSView>, f64)> = Vec::new();
    if let Some(heading) = heading {
        column.push((heading, SPACING));
    }
    if let Some(lead) = lead {
        column.push((Retained::into_super(Retained::into_super(lead)), SPACING));
    }
    if let Some(warning) = warning {
        column.push((warning, SPACING));
    }
    if has_body {
        column.push((Retained::into_super(body), SPACING));
    }
    if let Some(last) = column.last_mut() {
        last.1 = 0.0;
    }
    let column_height: f64 = column
        .iter()
        .map(|(view, gap)| view.frame().size.height + gap)
        .sum();
    let height = PADDING + column_height + turn_height + footer_height + PADDING;

    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, full, height));

    // AppKit's origin is at the bottom: lay out from the buttons upwards.
    let mut y = PADDING + footer_height;
    if let Some(turn) = &turn {
        turn.setFrameOrigin(NSPoint::new(PADDING, y));
        content.addSubview(turn);
        y += turn_height;
    }
    if barred {
        let color = if banner {
            tone_color.clone()
        } else {
            NSColor::tertiaryLabelColor()
        };
        let bar = glass::pill(mtm, &color, BAR / 2.0);
        bar.setFrame(rect(PADDING, y, BAR, column_height));
        content.addSubview(&bar);
    }
    for (view, gap) in column.iter().rev() {
        view.setFrameOrigin(NSPoint::new(PADDING + indent, y));
        content.addSubview(view);
        y += view.frame().size.height + gap;
    }

    let mut buttons = code_buttons.into_inner();
    // Quiet top-right close button so every sheet can be dismissed by mouse too.
    let close = button(
        mtm,
        "×",
        rect(full - PADDING - 18.0, height - PADDING - 18.0, 18.0, 18.0),
        move || on_action(UiAction::Dismiss),
    );
    close.view.setBordered(false);
    close.view.setFont(Some(&NSFont::systemFontOfSize(14.0)));
    close
        .view
        .setContentTintColor(Some(&NSColor::tertiaryLabelColor()));
    close
        .view
        .setAccessibilityLabel(Some(ns_string!("Close (Esc)")));
    close.view.setToolTip(Some(ns_string!("Close (Esc)")));
    content.addSubview(&close.view);
    buttons.push(close);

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

    let accent = sheet.turn.map(|_| NSColor::systemBlueColor());
    (
        glass::tinted(mtm, &content, RADIUS, accent.as_deref()),
        buttons,
    )
}

/// Says that the conversation waits for the user: a symbol and words in the
/// accent color, the symbol breathing while the microphone is open.
fn turn_row(
    mtm: MainThreadMarker,
    turn: Turn,
    custom_label: Option<&str>,
    width: f64,
) -> Retained<NSView> {
    let row = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, width, TURN_HEIGHT));
    let accent = NSColor::systemBlueColor();
    let name = match turn {
        Turn::Listening => "waveform",
        Turn::Paused => "ellipsis.bubble.fill",
    };
    let image = NSImageView::initWithFrame(
        NSImageView::alloc(mtm),
        rect(0.0, 0.0, TURN_HEIGHT, TURN_HEIGHT),
    );
    image.setImage(
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            None,
        )
        .as_deref(),
    );
    // SAFETY: reading an immutable AppKit constant.
    let weight = unsafe { objc2_app_kit::NSFontWeightSemibold };
    image.setSymbolConfiguration(Some(
        &NSImageSymbolConfiguration::configurationWithPointSize_weight(TURN_SYMBOL, weight),
    ));
    image.setContentTintColor(Some(&accent));
    // The words carry the meaning for screen readers.
    image.setAccessibilityElement(false);
    if turn == Turn::Listening && !reduce_motion() {
        image.setWantsLayer(true);
        if let Some(layer) = image.layer() {
            let breath = CABasicAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
            // SAFETY: `opacity` animates between numbers.
            unsafe {
                breath.setFromValue(Some(&NSNumber::new_f64(0.35)));
                breath.setToValue(Some(&NSNumber::new_f64(1.0)));
            }
            breath.setDuration(BREATH_SECONDS);
            breath.setAutoreverses(true);
            breath.setRepeatCount(f32::INFINITY);
            layer.addAnimation_forKey(&breath, Some(ns_string!("breath")));
        }
    }
    row.addSubview(&image);

    let label_text = custom_label.unwrap_or_else(|| turn.label());
    let text = NSTextField::labelWithString(&NSString::from_str(label_text), mtm);
    // SAFETY: reading an immutable AppKit constant.
    let medium = unsafe { objc2_app_kit::NSFontWeightMedium };
    text.setFont(Some(&NSFont::systemFontOfSize_weight(
        NSFont::smallSystemFontSize(),
        medium,
    )));
    text.setTextColor(Some(&accent));
    // A narrow panel shortens the words rather than cutting them silently.
    text.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    text.sizeToFit();
    let size = text.frame().size;
    let x = TURN_HEIGHT + 4.0;
    text.setFrame(rect(
        x,
        (TURN_HEIGHT - size.height) / 2.0,
        (width - x).min(size.width),
        size.height,
    ));
    row.addSubview(&text);
    row
}

/// How tall the text may grow before it scrolls, on the screen in use.
fn tallest_body(mtm: MainThreadMarker) -> f64 {
    NSScreen::mainScreen(mtm)
        .map_or(MIN_BODY, |screen| {
            screen.visibleFrame().size.height * SCREEN_SHARE
        })
        .clamp(MIN_BODY, MAX_BODY)
}

/// A button as wide as its words need.
fn made_button(
    mtm: MainThreadMarker,
    spec: &Button,
    accept_state: AcceptState,
    on_action: fn(UiAction),
) -> ActionButton {
    let action = spec.action.clone();
    let is_accept = matches!(spec.action, UiAction::Accept(_));
    let title = if is_accept && accept_state == AcceptState::KeyReady {
        format!("{} ↵", spec.label)
    } else {
        spec.label.clone()
    };
    let made = button(
        mtm,
        &title,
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
    if is_accept {
        made.view.setBezelColor(Some(&NSColor::systemBlueColor()));
        if accept_state == AcceptState::Locked {
            made.view.setEnabled(false);
        }
    }
    made.view
        .setAccessibilityLabel(Some(&NSString::from_str(&spec.accessibility_label)));
    made
}

/// Splits an untrusted-content notice from any previous step output so the
/// warning stays pinned above the scroll area while the result scrolls below
/// the proposed command in one unified scroll view.
fn split_context(text: &str) -> (Option<&str>, Option<&str>) {
    if !text.starts_with(UNTRUSTED_PREFIX) {
        return (None, Some(text));
    }
    match text.split_once("\n\n") {
        Some((warning, rest)) if !rest.trim().is_empty() => (Some(warning), Some(rest)),
        _ => (Some(text), None),
    }
}

/// Exact command/input inside a rounded monospace box, with an LTR override on
/// every line so bidirectional text cannot reorder what will run.
fn exact_box(mtm: MainThreadMarker, body: &str, width: f64) -> Retained<NSView> {
    let ordered: Vec<String> = body
        .split('\n')
        .map(|line| format!("\u{202D}{line}"))
        .collect();
    let inner = label(
        mtm,
        &ordered.join("\n"),
        Style::Fixed,
        width - 2.0 * CODE_PADDING,
    );
    inner.setFrameOrigin(NSPoint::new(CODE_PADDING, CODE_PADDING));
    let height = inner.frame().size.height + 2.0 * CODE_PADDING;

    let panel = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, width, height));
    panel.setBoxType(NSBoxType::Custom);
    panel.setTitlePosition(NSTitlePosition::NoTitle);
    panel.setContentViewMargins(NSSize::new(0.0, 0.0));
    panel.setBorderWidth(0.0);
    panel.setCornerRadius(CODE_RADIUS);
    panel.setFillColor(&NSColor::quaternaryLabelColor().colorWithAlphaComponent(0.08));
    panel.addSubview(&inner);

    // Wrap in a flipped container so NSScrollView always opens at the top of a
    // long command even when there is no context below it.
    let container = SheetColumn::alloc(mtm).set_ivars(());
    // SAFETY: NSView's designated initializer.
    let container: Retained<SheetColumn> =
        unsafe { msg_send![super(container), initWithFrame: rect(0.0, 0.0, width, height)] };
    container.addSubview(&panel);
    Retained::into_super(container)
}

/// Stacks the main body above muted previous-step context in one flipped view
/// so approval cards never show two stacked scrollbars.
fn stack_with_context(
    mtm: MainThreadMarker,
    main: Retained<NSView>,
    context: &str,
    width: f64,
) -> Retained<NSView> {
    let column = SheetColumn::alloc(mtm).set_ivars(());
    // SAFETY: NSView's designated initializer.
    let column: Retained<SheetColumn> =
        unsafe { msg_send![super(column), initWithFrame: rect(0.0, 0.0, width, 0.0)] };

    main.setFrameOrigin(NSPoint::new(0.0, 0.0));
    let mut y = main.frame().size.height;
    column.addSubview(&main);

    y += DIVIDER_GAP;
    let divider = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, y, width, 1.0));
    divider.setBoxType(NSBoxType::Separator);
    column.addSubview(&divider);
    y += 1.0 + DIVIDER_GAP;

    let ctx = label(mtm, context, Style::Muted, width);
    ctx.setFrameOrigin(NSPoint::new(0.0, y));
    y += ctx.frame().size.height;
    column.addSubview(&ctx);

    column.setFrameSize(NSSize::new(width, y));
    Retained::into_super(column)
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
    /// Secondary context such as previous tool output.
    Muted,
    /// Compact untrusted-content notice pinned above the command.
    Warning,
    /// A quiet title above the text it introduces.
    Heading,
    Fixed,
    /// The first line of a headline.
    Lead,
    /// One value, shown big.
    Figure,
}

/// The rounded variant of `font`, which suits numbers shown big.
fn rounded(font: Retained<NSFont>) -> Retained<NSFont> {
    // SAFETY: reading an immutable AppKit constant.
    let design = unsafe { objc2_app_kit::NSFontDescriptorSystemDesignRounded };
    font.fontDescriptor()
        .fontDescriptorWithDesign(design)
        .and_then(|descriptor| NSFont::fontWithDescriptor_size(&descriptor, font.pointSize()))
        .unwrap_or(font)
}

/// An SF Symbol of `points` in `color`, hidden from screen readers: the
/// words beside it carry the meaning.
fn symbol_view(
    mtm: MainThreadMarker,
    name: &str,
    points: f64,
    color: &NSColor,
) -> Retained<NSImageView> {
    let image = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0.0, 0.0, points, points));
    image.setImage(
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            None,
        )
        .as_deref(),
    );
    // SAFETY: reading an immutable AppKit constant.
    let weight = unsafe { objc2_app_kit::NSFontWeightSemibold };
    image.setSymbolConfiguration(Some(
        &NSImageSymbolConfiguration::configurationWithPointSize_weight(points * 0.86, weight),
    ));
    image.setContentTintColor(Some(color));
    image.setAccessibilityElement(false);
    image
}

/// Wrapping text sized to its content.
fn label(mtm: MainThreadMarker, text: &str, style: Style, width: f64) -> Retained<NSTextField> {
    let field = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    let size = NSFont::systemFontSize();
    // SAFETY: reading an immutable AppKit constant.
    let regular = unsafe { objc2_app_kit::NSFontWeightRegular };
    let font = match style {
        Style::Plain | Style::Muted => NSFont::systemFontOfSize(size),
        Style::Warning => NSFont::systemFontOfSize(NSFont::smallSystemFontSize()),
        Style::Heading => NSFont::boldSystemFontOfSize(NSFont::smallSystemFontSize()),
        Style::Fixed => NSFont::monospacedSystemFontOfSize_weight(size, regular),
        // SAFETY: reading an immutable AppKit constant.
        Style::Lead => NSFont::systemFontOfSize_weight(LEAD_POINTS, unsafe {
            objc2_app_kit::NSFontWeightSemibold
        }),
        Style::Figure => rounded(NSFont::systemFontOfSize_weight(FIGURE_POINTS, unsafe {
            // SAFETY: reading an immutable AppKit constant.
            objc2_app_kit::NSFontWeightBold
        })),
    };
    field.setFont(Some(&font));
    let color = match style {
        Style::Heading | Style::Muted => NSColor::secondaryLabelColor(),
        Style::Warning => NSColor::systemOrangeColor(),
        Style::Plain | Style::Fixed | Style::Lead | Style::Figure => NSColor::labelColor(),
    };
    field.setTextColor(Some(&color));
    // Selecting text would need keyboard focus; code keeps its Copy button.
    field.setSelectable(false);
    let fitted = field.sizeThatFits(NSSize::new(width, f64::MAX));
    field.setFrameSize(NSSize::new(width, fitted.height));
    field
}

#[cfg(test)]
mod tests {
    use super::split_context;

    #[test]
    fn split_context_separates_untrusted_warning_from_previous_output() {
        let both = "Untrusted content was read in this session — review carefully before accepting.\n\nResult of “Run command”:\nok";
        assert_eq!(
            split_context(both),
            (
                Some(
                    "Untrusted content was read in this session — review carefully before accepting."
                ),
                Some("Result of “Run command”:\nok"),
            )
        );
        let warning_only =
            "Untrusted content was read in this session — review carefully before accepting.";
        assert_eq!(split_context(warning_only), (Some(warning_only), None));
        let output_only = "Result of “Run command”:\nhello";
        assert_eq!(split_context(output_only), (None, Some(output_only)));
    }
}
