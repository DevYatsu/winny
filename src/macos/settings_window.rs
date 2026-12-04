//! The settings window. Unlike the overlay, it is an ordinary window that
//! takes keyboard focus.

use std::cell::RefCell;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, Message, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBox, NSBoxType, NSColor, NSControlSize,
    NSFont, NSImage, NSImageSymbolConfiguration, NSImageView, NSLineBreakMode, NSMenu, NSMenuItem,
    NSPopUpButton, NSSecureTextField, NSTextField, NSTextFieldBezelStyle, NSTitlePosition, NSView,
    NSWindow, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSSize, NSString, ns_string};
use serde_json::{Value, json};

use super::app;
use super::button::{ActionButton, button};
use super::keychain::Keychain;
use super::listener;
use super::log::log;
use super::render::rect;
use crate::adapters::config_file;
use crate::core::config::{ApiKey, Config, Provider};
use crate::core::llm::BoxFuture;
use crate::core::settings::{Form, OPEN_SETTINGS};
use crate::core::tool::{Declaration, Preview, Risk, Tool, ToolResult};

const WIDTH: f64 = 500.0;
const MARGIN: f64 = 24.0;
/// The transparent title bar sits over the content.
const TITLEBAR: f64 = 12.0;
const HEADER_SYMBOL: f64 = 44.0;
const TITLE_POINTS: f64 = 20.0;
const LABEL: f64 = 120.0;
/// One row of a section: a label on the left, its control on the right.
const ROW: f64 = 42.0;
const ROW_INSET: f64 = 14.0;
const FIELD: f64 = 250.0;
const FIELD_HEIGHT: f64 = 24.0;
const SECTION_GAP: f64 = 20.0;
const CARD_RADIUS: f64 = 10.0;
const BUTTON: f64 = 92.0;
const BUTTON_HEIGHT: f64 = 28.0;
/// Kept free for a save error, so the window does not jump when one appears.
const ERROR_LINES: f64 = 30.0;

struct Controls {
    window: Retained<NSWindow>,
    provider: Retained<NSPopUpButton>,
    endpoint: Retained<NSTextField>,
    model: Retained<NSTextField>,
    key: Retained<NSSecureTextField>,
    language: Retained<NSPopUpButton>,
    /// The tag behind each language item. Empty is the system language.
    languages: Vec<String>,
    hotkey: Retained<NSTextField>,
    error: Retained<NSTextField>,
    _buttons: [ActionButton; 2],
}

thread_local! {
    static OPEN: RefCell<Option<Controls>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq)]
pub enum Purpose {
    Settings,
    /// Shown at launch while winny is not set up.
    Welcome,
}

/// Shows the window with the current settings. Must run on the main thread.
pub fn open(purpose: Purpose) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let (config, problem) = match config_file::load(&Keychain) {
        Ok(settings) => (settings.config, String::new()),
        Err(message) => (Config::default(), message),
    };
    let controls = build(mtm, purpose, &config, &problem);
    let application = NSApplication::sharedApplication(mtm);
    // Without an Edit menu, an agent app's text fields cannot paste.
    install_edit_menu(mtm);
    // The cooperative `activate` may be refused: winny is never frontmost.
    #[allow(deprecated)]
    application.activateIgnoringOtherApps(true);
    controls.window.center();
    controls.window.makeKeyAndOrderFront(None);
    OPEN.with(|open| {
        if let Some(old) = open.replace(Some(controls)) {
            old.window.close();
        }
    });
}

/// The window for default settings, never shown: for visual checks.
pub fn preview(mtm: MainThreadMarker, purpose: Purpose, problem: &str) -> Retained<NSWindow> {
    build(mtm, purpose, &Config::default(), problem).window
}

fn build(mtm: MainThreadMarker, purpose: Purpose, config: &Config, problem: &str) -> Controls {
    let form = Form::of(config);
    let text = |value: &str, placeholder: &str| {
        let field = NSTextField::textFieldWithString(&NSString::from_str(value), mtm);
        field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
        field
    };

    let provider = popup(mtm);
    for each in Provider::ALL {
        provider.addItemWithTitle(&NSString::from_str(each.name()));
    }
    provider.selectItemWithTitle(&NSString::from_str(form.provider.name()));
    let endpoint = text(&form.endpoint, "Provider default");
    let model = text(&form.model, "Provider default");
    let key = NSSecureTextField::initWithFrame(
        NSSecureTextField::alloc(mtm),
        rect(0.0, 0.0, FIELD, FIELD_HEIGHT),
    );
    key.setPlaceholderString(Some(if config.api_key.is_empty() {
        ns_string!("Required")
    } else {
        ns_string!("Stored in Keychain")
    }));
    let language = popup(mtm);
    let mut languages = vec![String::new()];
    language.addItemWithTitle(ns_string!("System language"));
    for listed in listener::on_device_languages() {
        // A language not yet downloaded says so: winny cannot listen in it.
        let title = if listed.ready {
            listed.name
        } else {
            format!("{} — not downloaded", listed.name)
        };
        language.addItemWithTitle(&NSString::from_str(&title));
        languages.push(listed.tag);
    }
    // A tag typed into the file stays selectable even if it is not listed.
    if !languages.contains(&form.language) {
        language.addItemWithTitle(&NSString::from_str(&form.language));
        languages.push(form.language.clone());
    }
    if let Some(index) = languages.iter().position(|tag| *tag == form.language) {
        language.selectItemAtIndex(index as isize);
    }
    let hotkey = text(&form.hotkey, "option+a");
    for field in [&endpoint, &model, &hotkey] {
        field.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
    }
    key.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);

    let (title, subtitle, note) = match purpose {
        Purpose::Settings => (
            "Settings",
            "Choose the model winny talks to and how it listens.",
            "A new hotkey applies after a restart. To add or download a language, use \
             System Settings › Keyboard › Dictation."
                .to_owned(),
        ),
        Purpose::Welcome => (
            "Welcome to winny",
            "Add an API key to get started.",
            format!(
                "Then press {} and speak. macOS asks for the microphone and speech \
                 recognition the first time. Say “settings” to come back here.",
                config.hotkey
            ),
        ),
    };
    let sections: [(&str, Vec<(&str, &NSView)>); 2] = [
        (
            "Model",
            vec![
                ("Provider", &**provider),
                ("Model", &**model),
                ("API key", &**key),
                ("Endpoint", &**endpoint),
            ],
        ),
        (
            "Voice",
            vec![("Language", &**language), ("Hotkey", &**hotkey)],
        ),
    ];

    // Laid out top to bottom, then flipped into AppKit's bottom-up frames.
    let mut placed: Vec<(Retained<NSView>, f64, f64, f64, f64)> = Vec::new();
    let mut top = MARGIN + TITLEBAR;
    let symbol = symbol(mtm, "waveform.circle.fill", HEADER_SYMBOL);
    placed.push((symbol, MARGIN, top, HEADER_SYMBOL, HEADER_SYMBOL));
    let text_x = MARGIN + HEADER_SYMBOL + 12.0;
    let heading = styled(mtm, title, NSFont::boldSystemFontOfSize(TITLE_POINTS), None);
    placed.push((heading, text_x, top + 2.0, WIDTH - text_x - MARGIN, 24.0));
    let sub = styled(
        mtm,
        subtitle,
        NSFont::systemFontOfSize(NSFont::systemFontSize()),
        Some(&NSColor::secondaryLabelColor()),
    );
    placed.push((sub, text_x, top + 26.0, WIDTH - text_x - MARGIN, 18.0));
    top += HEADER_SYMBOL + 22.0;

    let inner = WIDTH - 2.0 * MARGIN;
    for (name, rows) in &sections {
        // SAFETY: reading an immutable AppKit constant.
        let semibold = unsafe { objc2_app_kit::NSFontWeightSemibold };
        let caption = styled(
            mtm,
            name,
            NSFont::systemFontOfSize_weight(NSFont::systemFontSize(), semibold),
            None,
        );
        placed.push((caption, MARGIN + 4.0, top, inner, 18.0));
        top += 24.0;
        let group = card(mtm);
        let height = rows.len() as f64 * ROW;
        placed.push((Retained::into_super(group), MARGIN, top, inner, height));
        for (i, (label, control)) in rows.iter().enumerate() {
            let row_top = top + i as f64 * ROW;
            let label = styled(
                mtm,
                label,
                NSFont::systemFontOfSize(NSFont::systemFontSize()),
                None,
            );
            placed.push((
                label,
                MARGIN + ROW_INSET,
                row_top + (ROW - 17.0) / 2.0,
                LABEL,
                17.0,
            ));
            control.setAccessibilityLabel(Some(&NSString::from_str(rows[i].0)));
            let field_x = WIDTH - MARGIN - ROW_INSET - FIELD;
            control.setFrame(rect(0.0, 0.0, FIELD, FIELD_HEIGHT));
            placed.push((
                control.retain(),
                field_x,
                row_top + (ROW - FIELD_HEIGHT) / 2.0,
                FIELD,
                FIELD_HEIGHT,
            ));
            if i + 1 < rows.len() {
                let line = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, 1.0, 1.0));
                line.setBoxType(NSBoxType::Separator);
                placed.push((
                    Retained::into_super(line),
                    MARGIN + ROW_INSET,
                    row_top + ROW,
                    inner - 2.0 * ROW_INSET,
                    1.0,
                ));
            }
        }
        top += height + SECTION_GAP;
    }

    let small = NSFont::systemFontOfSize(NSFont::smallSystemFontSize());
    let note = NSTextField::wrappingLabelWithString(&NSString::from_str(&note), mtm);
    note.setFont(Some(&small));
    note.setTextColor(Some(&NSColor::secondaryLabelColor()));
    let note_height = note.sizeThatFits(NSSize::new(inner - 8.0, f64::MAX)).height;
    placed.push((
        Retained::into_super(Retained::into_super(note)),
        MARGIN + 4.0,
        top - SECTION_GAP + 8.0,
        inner - 8.0,
        note_height,
    ));
    top += note_height - SECTION_GAP + 8.0 + 16.0;

    let error = NSTextField::wrappingLabelWithString(&NSString::from_str(problem), mtm);
    error.setFont(Some(&small));
    error.setTextColor(Some(&NSColor::systemRedColor()));
    // Room for a long message, such as one naming the config file's path.
    let error_height = if problem.is_empty() {
        ERROR_LINES
    } else {
        error
            .sizeThatFits(NSSize::new(inner - 8.0, f64::MAX))
            .height
            .max(ERROR_LINES)
    };
    placed.push((
        Retained::into_super(Retained::into_super(error.clone())),
        MARGIN + 4.0,
        top - 8.0,
        inner - 8.0,
        error_height,
    ));
    top += error_height;
    let cancel = button(mtm, "Cancel", rect(0.0, 0.0, BUTTON, BUTTON_HEIGHT), || {
        OPEN.with(|open| {
            if let Some(controls) = open.borrow().as_ref() {
                controls.window.close();
            }
        });
    });
    cancel.view.setKeyEquivalent(ns_string!("\u{1b}"));
    let save = button(mtm, "Save", rect(0.0, 0.0, BUTTON, BUTTON_HEIGHT), save);
    // Return is the default button's key, which also tints it.
    save.view.setKeyEquivalent(ns_string!("\r"));
    for (view, x) in [
        (&cancel.view, WIDTH - MARGIN - 2.0 * BUTTON - 10.0),
        (&save.view, WIDTH - MARGIN - BUTTON),
    ] {
        view.setControlSize(NSControlSize::Large);
        placed.push((
            Retained::into_super(Retained::into_super(view.clone())),
            x,
            top,
            BUTTON,
            BUTTON_HEIGHT,
        ));
    }
    let height = top + BUTTON_HEIGHT + MARGIN;

    // SAFETY: a plain window initializer.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, WIDTH, height),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::FullSizeContentView,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: `Retained` owns the window, so AppKit must not release it.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(title));
    // The header names the window; a second title above it would repeat it.
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitlebarAppearsTransparent(true);
    window.setMovableByWindowBackground(true);
    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, height));
    for (view, x, top, width, tall) in &placed {
        view.setFrame(rect(*x, height - top - tall, *width, *tall));
        content.addSubview(view);
    }
    window.setContentView(Some(&content));
    // Tab follows the rows, not the order the views were made in.
    window.setAutorecalculatesKeyViewLoop(true);
    window.setInitialFirstResponder(Some(if config.api_key.is_empty() {
        &key
    } else {
        &model
    }));

    Controls {
        window,
        provider,
        endpoint,
        model,
        key,
        language,
        languages,
        hotkey,
        error,
        _buttons: [cancel, save],
    }
}

/// A label in `font`, in the label color unless another is given.
fn styled(
    mtm: MainThreadMarker,
    text: &str,
    font: Retained<NSFont>,
    color: Option<&NSColor>,
) -> Retained<NSView> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(&font));
    field.setTextColor(Some(color.unwrap_or(&NSColor::labelColor())));
    field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    Retained::into_super(Retained::into_super(field))
}

/// The rounded group that holds a section's rows, as in System Settings.
fn card(mtm: MainThreadMarker) -> Retained<NSBox> {
    let group = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, 1.0, 1.0));
    group.setBoxType(NSBoxType::Custom);
    group.setTitlePosition(NSTitlePosition::NoTitle);
    group.setCornerRadius(CARD_RADIUS);
    group.setBorderWidth(1.0);
    group.setBorderColor(&NSColor::separatorColor());
    group.setFillColor(&NSColor::quaternarySystemFillColor());
    group
}

fn symbol(mtm: MainThreadMarker, name: &str, points: f64) -> Retained<NSView> {
    let image = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0.0, 0.0, points, points));
    image.setImage(
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            None,
        )
        .as_deref(),
    );
    image.setSymbolConfiguration(Some(
        &NSImageSymbolConfiguration::configurationWithPointSize_weight(
            points * 0.9,
            // SAFETY: reading an immutable AppKit constant.
            unsafe { objc2_app_kit::NSFontWeightRegular },
        ),
    ));
    image.setContentTintColor(Some(&NSColor::systemBlueColor()));
    image.setAccessibilityElement(false);
    Retained::into_super(Retained::into_super(image))
}

fn save() {
    OPEN.with(|open| {
        let open = open.borrow();
        let Some(controls) = open.as_ref() else {
            return;
        };
        let chosen = controls.provider.titleOfSelectedItem();
        let provider = chosen
            .and_then(|title| Provider::named(&title.to_string()))
            .unwrap_or_default();
        let form = Form {
            provider,
            endpoint: controls.endpoint.stringValue().to_string(),
            model: controls.model.stringValue().to_string(),
            language: usize::try_from(controls.language.indexOfSelectedItem())
                .ok()
                .and_then(|index| controls.languages.get(index).cloned())
                .unwrap_or_default(),
            hotkey: controls.hotkey.stringValue().to_string(),
        };
        let typed = controls.key.stringValue().to_string();
        let key = (!typed.trim().is_empty()).then(|| ApiKey::new(typed.trim().to_owned()));
        match config_file::save(&form, key.as_ref(), &Keychain) {
            Ok(()) => {
                log!("settings saved");
                controls.window.close();
            }
            Err(message) => controls.error.setStringValue(&NSString::from_str(&message)),
        }
    });
}

fn popup(mtm: MainThreadMarker) -> Retained<NSPopUpButton> {
    NSPopUpButton::initWithFrame_pullsDown(
        NSPopUpButton::alloc(mtm),
        rect(0.0, 0.0, FIELD, FIELD_HEIGHT),
        false,
    )
}

/// Key equivalents for text editing reach the fields only through a menu.
pub(super) fn install_edit_menu(mtm: MainThreadMarker) {
    let application = NSApplication::sharedApplication(mtm);
    if application.mainMenu().is_some() {
        return;
    }
    let edit = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Edit"));
    for (title, action, key) in [
        ("Undo", sel!(undo:), "z"),
        ("Cut", sel!(cut:), "x"),
        ("Copy", sel!(copy:), "c"),
        ("Paste", sel!(paste:), "v"),
        ("Select All", sel!(selectAll:), "a"),
        ("Close Window", sel!(performClose:), "w"),
    ] {
        // SAFETY: standard responder-chain actions.
        unsafe {
            edit.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            );
        }
    }
    let holder = NSMenuItem::new(mtm);
    holder.setSubmenu(Some(&edit));
    let menu = NSMenu::new(mtm);
    menu.addItem(&holder);
    application.setMainMenu(Some(&menu));
}

/// Lets the model open the window for phrasings the local check misses.
pub struct OpenSettings;

impl Tool for OpenSettings {
    fn name(&self) -> &'static str {
        OPEN_SETTINGS
    }

    fn description(&self) -> &'static str {
        "Open winny's own settings window. It holds the AI provider, endpoint, model, API key, \
         speech recognition language and hotkey. Call it whenever the user wants to see or \
         change any of these, or says winny misunderstands their language, or asks for \
         winny's settings in any words. Not for another app's settings, nor the Mac's \
         System Settings: open those with open_app."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Write,
            permissions: &[],
            timeout: Duration::from_secs(5),
            output_cap: 256,
            always_needs_approval: false,
            reads_untrusted: false,
        }
    }

    fn preview(&self, _arguments: &Value) -> Preview {
        Preview {
            title: "Open settings".into(),
            input: String::new(),
        }
    }

    fn execute(&self, _arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async {
            app::on_main(|_| open(Purpose::Settings));
            ToolResult::ok("The settings window is open. Reply with no text.")
        })
    }
}
