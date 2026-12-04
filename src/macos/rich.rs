//! Draws the Markdown of an answer: styled text, and code on its own
//! background with highlighting.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAttributedStringNSStringDrawing, NSBackgroundColorAttributeName, NSBox, NSBoxType, NSColor,
    NSFont, NSFontAttributeName, NSFontManager, NSFontTraitMask, NSForegroundColorAttributeName,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSStrikethroughStyleAttributeName,
    NSTextField, NSTitlePosition, NSView,
};
use objc2_foundation::{
    NSAttributedString, NSMutableAttributedString, NSNumber, NSPoint, NSRect, NSSize, NSString,
};

use super::render::rect;
use crate::core::highlight::{Token, highlight};
use crate::core::markdown::{self, Block, Style};

const TEXT_POINTS: f64 = 13.0;
const CODE_POINTS: f64 = 12.0;
const LINE_SPACING: f64 = 2.5;
const BLOCK_SPACING: f64 = 6.0;
/// The height of the empty line between two paragraphs.
const PARAGRAPH_GAP: f64 = 7.0;
const CODE_PADDING: f64 = 8.0;
const CODE_RADIUS: f64 = 8.0;
/// Room between a code block's edge and the buttons in its corner.
const CORNER_INSET: f64 = 5.0;
const CORNER_ALPHA: f64 = 0.55;

define_class!(
    // SAFETY: NSView allows subclassing, and the class has no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyColumn"]
    #[ivars = ()]
    struct Column;

    impl Column {
        // Lays out from the top, so a scroll view opens at the start.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

/// The answer as a view `width` points wide, sized to its content. `corner`
/// supplies the buttons for the code block with a given index: they sit in
/// its top right corner, over the code.
pub fn view(
    mtm: MainThreadMarker,
    source: &str,
    width: f64,
    corner: &mut dyn FnMut(usize) -> Vec<Retained<NSView>>,
) -> Retained<NSView> {
    let column = Column::alloc(mtm).set_ivars(());
    // SAFETY: NSView's designated initializer.
    let column: Retained<Column> =
        unsafe { msg_send![super(column), initWithFrame: rect(0.0, 0.0, width, 0.0)] };
    let mut y = 0.0;
    let mut code_blocks = 0;
    let mut buttons = Vec::new();
    for (i, block) in markdown::parse(source).iter().enumerate() {
        if i > 0 {
            y += BLOCK_SPACING;
        }
        let child: Retained<NSView> = match block {
            Block::Text(spans) => {
                let text = NSMutableAttributedString::new();
                for span in spans {
                    text.appendAttributedString(&styled(mtm, &span.text, span.style));
                }
                let plain: String = spans.iter().map(|span| span.text.as_str()).collect();
                shape_lines(&text, &plain);
                Retained::into_super(Retained::into_super(label(mtm, &text, width)))
            }
            Block::Code { language, text, .. } => {
                buttons = corner(code_blocks);
                // The code wraps short of the buttons, which never cover it.
                let reserved: f64 = buttons
                    .iter()
                    .map(|b| b.frame().size.width + CORNER_INSET)
                    .sum();
                code(mtm, language, text, width, reserved)
            }
        };
        child.setFrameOrigin(NSPoint::new(0.0, y));
        column.addSubview(&child);
        if matches!(block, Block::Code { .. }) {
            let mut right = width - CORNER_INSET;
            for button in std::mem::take(&mut buttons) {
                let size = button.frame().size;
                right -= size.width;
                button.setFrameOrigin(NSPoint::new(right, y + CORNER_INSET));
                // Faint until it matters: the code stays readable beneath.
                button.setAlphaValue(CORNER_ALPHA);
                column.addSubview(&button);
                right -= 4.0;
            }
            code_blocks += 1;
        }
        y += child.frame().size.height;
    }
    column.setFrameSize(NSSize::new(width, y));
    Retained::into_super(column)
}

/// Gives each line the paragraph style that makes the text easy to scan: an
/// empty line between paragraphs is a short gap rather than a full line, and
/// a list item that wraps lines up under its first word, not its marker.
fn shape_lines(text: &NSMutableAttributedString, plain: &str) {
    let marker_font = NSFont::systemFontOfSize(TEXT_POINTS);
    let mut start = 0;
    for line in plain.split_inclusive('\n') {
        let length = line.encode_utf16().count();
        let range = objc2_foundation::NSRange::new(start, length);
        start += length;
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setLineSpacing(LINE_SPACING);
        let content = line.trim_end_matches('\n');
        if content.is_empty() {
            paragraph.setMaximumLineHeight(PARAGRAPH_GAP);
        } else if let Some(marker) = list_marker(content) {
            // SAFETY: the dictionary maps the font key to an NSFont.
            let measured = unsafe {
                NSAttributedString::new_with_attributes(
                    &NSString::from_str(marker),
                    &attributes(&marker_font),
                )
            };
            paragraph.setHeadIndent(measured.size().width);
        } else {
            continue;
        }
        // SAFETY: the paragraph style attribute takes an NSParagraphStyle.
        unsafe { text.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, range) };
    }
}

/// The indent and marker at the start of a list item, as the Markdown builder
/// writes them: "•  " or "12.  ", after four spaces per nesting level.
fn list_marker(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ');
    let marker = if rest.starts_with("•  ") {
        "•  ".len()
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || !rest[digits..].starts_with(".  ") {
            return None;
        }
        digits + ".  ".len()
    };
    Some(&line[..line.len() - rest.len() + marker])
}

fn attributes(
    font: &NSFont,
) -> Retained<objc2_foundation::NSDictionary<objc2_foundation::NSAttributedStringKey, AnyObject>> {
    // SAFETY: the font attribute takes an NSFont.
    let key = unsafe { NSFontAttributeName };
    objc2_foundation::NSDictionary::from_slices(&[key], &[font as &AnyObject])
}

fn styled(mtm: MainThreadMarker, text: &str, style: Style) -> Retained<NSAttributedString> {
    // SAFETY: reading immutable AppKit constants.
    let (regular, semibold) = unsafe {
        (
            objc2_app_kit::NSFontWeightRegular,
            objc2_app_kit::NSFontWeightSemibold,
        )
    };
    // Headings stay close to the body size: the overlay is not a document.
    let size = match style.heading {
        0 => TEXT_POINTS,
        1 => TEXT_POINTS + 3.0,
        2 => TEXT_POINTS + 1.5,
        _ => TEXT_POINTS,
    };
    let weight = if style.bold || style.heading > 0 {
        semibold
    } else {
        regular
    };
    let mut font = if style.code {
        NSFont::monospacedSystemFontOfSize_weight(CODE_POINTS, weight)
    } else {
        NSFont::systemFontOfSize_weight(size, weight)
    };
    if style.italic {
        font = NSFontManager::sharedFontManager(mtm)
            .convertFont_toHaveTrait(&font, NSFontTraitMask::ItalicFontMask);
    }
    let color = if style.muted {
        NSColor::secondaryLabelColor()
    } else {
        NSColor::labelColor()
    };
    let background = style.code.then(NSColor::quaternaryLabelColor);
    let result = attributed(text, &font, &color, background.as_deref());
    if style.strike {
        let whole = objc2_foundation::NSRange::new(0, result.length());
        // SAFETY: the strikethrough attribute takes a number.
        unsafe {
            result.addAttribute_value_range(
                NSStrikethroughStyleAttributeName,
                &NSNumber::new_isize(1),
                whole,
            );
        }
    }
    Retained::into_super(result)
}

fn attributed(
    text: &str,
    font: &NSFont,
    color: &NSColor,
    background: Option<&NSColor>,
) -> Retained<NSMutableAttributedString> {
    let result = NSMutableAttributedString::from_nsstring(&NSString::from_str(text));
    let whole = objc2_foundation::NSRange::new(0, result.length());
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setLineSpacing(LINE_SPACING);
    // SAFETY: each attribute name is paired with the class it documents.
    unsafe {
        let add = |name, value: &AnyObject| result.addAttribute_value_range(name, value, whole);
        add(NSFontAttributeName, font);
        add(NSForegroundColorAttributeName, color);
        add(NSParagraphStyleAttributeName, &paragraph);
        if let Some(background) = background {
            add(NSBackgroundColorAttributeName, background);
        }
    }
    result
}

/// Wrapping text sized to its content.
fn label(mtm: MainThreadMarker, text: &NSAttributedString, width: f64) -> Retained<NSTextField> {
    let field = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
    field.setAttributedStringValue(text);
    field.setSelectable(false);
    let fitted = field.sizeThatFits(NSSize::new(width, f64::MAX));
    field.setFrame(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(width, fitted.height),
    ));
    field
}

/// A rounded box of highlighted fixed-width text.
fn code(
    mtm: MainThreadMarker,
    language: &str,
    source: &str,
    width: f64,
    reserved: f64,
) -> Retained<NSView> {
    // SAFETY: reading an immutable AppKit constant.
    let regular = unsafe { objc2_app_kit::NSFontWeightRegular };
    let font = NSFont::monospacedSystemFontOfSize_weight(CODE_POINTS, regular);
    let text = NSMutableAttributedString::new();
    for (token, piece) in highlight(language, source) {
        let color = match token {
            Token::Plain => NSColor::labelColor(),
            Token::Keyword => NSColor::systemPinkColor(),
            Token::Text => NSColor::systemOrangeColor(),
            Token::Number => NSColor::systemPurpleColor(),
            Token::Comment => NSColor::secondaryLabelColor(),
        };
        text.appendAttributedString(&attributed(&piece, &font, &color, None));
    }
    let inner = label(mtm, &text, width - 2.0 * CODE_PADDING - reserved);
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
    Retained::into_super(panel)
}

#[cfg(test)]
mod tests {
    use super::list_marker;

    #[test]
    fn list_markers_are_found_with_their_indent() {
        assert_eq!(list_marker("•  milk"), Some("•  "));
        assert_eq!(list_marker("12.  step"), Some("12.  "));
        assert_eq!(list_marker("    •  nested"), Some("    •  "));
        assert_eq!(list_marker("2024. was a year"), None);
        assert_eq!(list_marker("plain"), None);
    }
}
