//! Draws the Markdown of an answer: styled text, and code on its own
//! background with highlighting.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackgroundColorAttributeName, NSBox, NSBoxType, NSColor, NSFont, NSFontAttributeName,
    NSFontManager, NSFontTraitMask, NSForegroundColorAttributeName, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSStrikethroughStyleAttributeName, NSTextField, NSTitlePosition,
    NSView,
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
const CODE_PADDING: f64 = 8.0;
const CODE_RADIUS: f64 = 8.0;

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

/// The answer as a view `width` points wide, sized to its content. `under`
/// supplies the buttons that go below the code block with a given index.
pub fn view(
    mtm: MainThreadMarker,
    source: &str,
    width: f64,
    under: &mut dyn FnMut(usize) -> Vec<Retained<NSView>>,
) -> Retained<NSView> {
    let column = Column::alloc(mtm).set_ivars(());
    // SAFETY: NSView's designated initializer.
    let column: Retained<Column> =
        unsafe { msg_send![super(column), initWithFrame: rect(0.0, 0.0, width, 0.0)] };
    let mut y = 0.0;
    let mut code_blocks = 0;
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
                Retained::into_super(Retained::into_super(label(mtm, &text, width)))
            }
            Block::Code { language, text } => code(mtm, language, text, width),
        };
        child.setFrameOrigin(NSPoint::new(0.0, y));
        y += child.frame().size.height;
        column.addSubview(&child);
        if matches!(block, Block::Code { .. }) {
            for button in under(code_blocks) {
                let size = button.frame().size;
                button.setFrameOrigin(NSPoint::new(width - size.width, y + 4.0));
                y += size.height + 4.0;
                column.addSubview(&button);
            }
            code_blocks += 1;
        }
    }
    column.setFrameSize(NSSize::new(width, y));
    Retained::into_super(column)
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
fn code(mtm: MainThreadMarker, language: &str, source: &str, width: f64) -> Retained<NSView> {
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
    let inner = label(mtm, &text, width - 2.0 * CODE_PADDING);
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
