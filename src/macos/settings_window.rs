//! The settings window. Unlike the overlay, it is an ordinary window that
//! takes keyboard focus.

use std::cell::RefCell;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSColor, NSFont, NSMenu, NSMenuItem,
    NSPopUpButton, NSSecureTextField, NSTextAlignment, NSTextField, NSView, NSWindow,
    NSWindowStyleMask,
};
use objc2_foundation::{NSString, ns_string};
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

const WIDTH: f64 = 520.0;
const HEIGHT: f64 = 340.0;
/// Room for the longer note shown on first launch.
const WELCOME_EXTRA: f64 = 48.0;
const MARGIN: f64 = 20.0;
const LABEL: f64 = 100.0;
const ROW: f64 = 36.0;
const FIELD: f64 = WIDTH - 2.0 * MARGIN - LABEL - 10.0;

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
    install_edit_menu(mtm, &application);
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

fn build(mtm: MainThreadMarker, purpose: Purpose, config: &Config, problem: &str) -> Controls {
    let extra = match purpose {
        Purpose::Settings => 0.0,
        Purpose::Welcome => WELCOME_EXTRA,
    };
    let height = HEIGHT + extra;
    // SAFETY: a plain window initializer.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, WIDTH, height),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: `Retained` owns the window, so AppKit must not release it.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(match purpose {
        Purpose::Settings => ns_string!("winny Settings"),
        Purpose::Welcome => ns_string!("Welcome to winny"),
    });
    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, height));
    let form = Form::of(config);
    let x = MARGIN + LABEL + 10.0;
    let mut y = height - MARGIN - 26.0;
    let mut row = |title: &str, field: &NSView| {
        let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        label.setAlignment(NSTextAlignment::Right);
        label.setFrame(rect(MARGIN, y + 3.0, LABEL, 18.0));
        field.setFrame(rect(x, y, FIELD, 24.0));
        field.setAccessibilityLabel(Some(&NSString::from_str(title)));
        content.addSubview(&label);
        content.addSubview(field);
        y -= ROW;
    };

    let provider = popup(mtm);
    for each in Provider::ALL {
        provider.addItemWithTitle(&NSString::from_str(each.name()));
    }
    provider.selectItemWithTitle(&NSString::from_str(form.provider.name()));
    let text = |value: &str, placeholder: &str| {
        let field = NSTextField::textFieldWithString(&NSString::from_str(value), mtm);
        field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
        field
    };
    let endpoint = text(&form.endpoint, "Provider default");
    let model = text(&form.model, "Provider default");
    let key = NSSecureTextField::initWithFrame(
        NSSecureTextField::alloc(mtm),
        rect(0.0, 0.0, FIELD, 24.0),
    );
    key.setPlaceholderString(Some(if config.api_key.is_empty() {
        ns_string!("None stored")
    } else {
        ns_string!("Stored in Keychain. Leave empty to keep it.")
    }));
    let language = popup(mtm);
    let mut languages = vec![String::new()];
    language.addItemWithTitle(ns_string!("System language"));
    for (tag, name) in listener::on_device_languages() {
        language.addItemWithTitle(&NSString::from_str(&format!("{name} ({tag})")));
        languages.push(tag);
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

    row("Provider", &provider);
    row("Endpoint", &endpoint);
    row("Model", &model);
    row("API key", &key);
    row("Language", &language);
    row("Hotkey", &hotkey);

    let note = match purpose {
        Purpose::Settings => {
            "A new hotkey applies after a restart. To list more languages, add them under \
             System Settings, Keyboard, Dictation."
                .to_owned()
        }
        Purpose::Welcome => format!(
            "Add your API key and click Save. Then press {} and speak. macOS asks for the \
             microphone and speech recognition the first time. Say “settings” to come back here.",
            config.hotkey
        ),
    };
    let note = NSTextField::wrappingLabelWithString(&NSString::from_str(&note), mtm);
    note.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    note.setTextColor(Some(&NSColor::secondaryLabelColor()));
    note.setFrame(rect(x, 76.0, FIELD, 32.0 + extra));
    content.addSubview(&note);

    let error = NSTextField::wrappingLabelWithString(&NSString::from_str(problem), mtm);
    error.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    error.setTextColor(Some(&NSColor::systemRedColor()));
    error.setFrame(rect(MARGIN, 44.0, WIDTH - 2.0 * MARGIN, 30.0));
    content.addSubview(&error);

    let cancel = button(
        mtm,
        "Cancel",
        rect(WIDTH - MARGIN - 200.0, 12.0, 96.0, 30.0),
        || {
            OPEN.with(|open| {
                if let Some(controls) = open.borrow().as_ref() {
                    controls.window.close();
                }
            });
        },
    );
    cancel.view.setKeyEquivalent(ns_string!("\u{1b}"));
    let save = button(
        mtm,
        "Save",
        rect(WIDTH - MARGIN - 96.0, 12.0, 96.0, 30.0),
        save,
    );
    save.view.setKeyEquivalent(ns_string!("\r"));
    content.addSubview(&cancel.view);
    content.addSubview(&save.view);
    window.setContentView(Some(&content));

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
        rect(0.0, 0.0, FIELD, 24.0),
        false,
    )
}

/// Key equivalents for text editing reach the fields only through a menu.
fn install_edit_menu(mtm: MainThreadMarker, application: &NSApplication) {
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
        "Open winny's own settings window, when the user asks to configure winny."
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
