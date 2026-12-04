//! The settings window. Unlike the overlay, it is an ordinary window that
//! takes keyboard focus.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBox, NSBoxType, NSColor, NSControlSize,
    NSEvent, NSEventMask, NSEventModifierFlags, NSFont, NSImage, NSImageSymbolConfiguration,
    NSImageView, NSLineBreakMode, NSMenu, NSMenuItem, NSPopUpButton, NSSecureTextField,
    NSTextField, NSTextFieldBezelStyle, NSTitlePosition, NSView, NSWindow, NSWindowStyleMask,
    NSWindowTitleVisibility,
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
use crate::core::config::{
    ANTHROPIC_ENDPOINT, ANTHROPIC_MODEL, ApiKey, Config, DEFAULT_ENDPOINT, DEFAULT_MODEL,
    OPENAI_ENDPOINT, OPENAI_MODEL, Provider,
};
use crate::core::llm::BoxFuture;
use crate::core::settings::{Form, OPEN_SETTINGS};
use crate::core::tool::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::core::view::format_hotkey;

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

define_class!(
    // SAFETY: NSObject has no subclassing requirements and no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyProviderTarget"]
    #[ivars = ()]
    struct ProviderTarget;

    unsafe impl NSObjectProtocol for ProviderTarget {}

    impl ProviderTarget {
        #[unsafe(method(providerChanged:))]
        fn provider_changed(&self, _sender: &AnyObject) {
            update_placeholders();
        }
    }
);

struct Controls {
    window: Retained<NSWindow>,
    provider: Retained<NSPopUpButton>,
    _provider_target: Retained<ProviderTarget>,
    endpoint: Retained<NSTextField>,
    model: Retained<NSTextField>,
    key: Retained<NSSecureTextField>,
    language: Retained<NSPopUpButton>,
    /// The tag behind each language item. Empty is the system language.
    languages: Vec<String>,
    hotkey: Retained<NSTextField>,
    error: Retained<NSTextField>,
    _buttons: Vec<ActionButton>,
    /// Active key-recording monitor while waiting for a new shortcut.
    recorder: Option<Retained<AnyObject>>,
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
    let provider_target = ProviderTarget::alloc(mtm).set_ivars(());
    // SAFETY: `init` is NSObject's designated initializer.
    let provider_target: Retained<ProviderTarget> = unsafe { msg_send![super(provider_target), init] };
    // SAFETY: `ProviderTarget` lives as long as `Controls`.
    unsafe {
        provider.setTarget(Some(&provider_target));
        provider.setAction(Some(sel!(providerChanged:)));
    }
    let (default_ep, default_mod) = provider_defaults(form.provider);
    let endpoint = text(&form.endpoint, default_ep);
    let model = text(&form.model, default_mod);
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
    language.setAutoenablesItems(false);
    let mut languages = vec![String::new()];
    language.addItemWithTitle(ns_string!("System language"));
    for listed in listener::on_device_languages() {
        // Disable languages not yet downloaded so the user cannot accidentally
        // break dictation (unless it is already the active saved language).
        let title = if listed.ready {
            listed.name
        } else {
            format!("{} — not downloaded", listed.name)
        };
        language.addItemWithTitle(&NSString::from_str(&title));
        if !listed.ready
            && listed.tag != form.language
            && let Some(item) = language.lastItem()
        {
            item.setEnabled(false);
        }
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
    let record_btn = button(mtm, "Record", rect(0.0, 0.0, 68.0, FIELD_HEIGHT), start_recording);
    let hotkey_row = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, FIELD, FIELD_HEIGHT));
    hotkey.setFrame(rect(0.0, 0.0, FIELD - 74.0, FIELD_HEIGHT));
    record_btn.view.setFrame(rect(FIELD - 68.0, 0.0, 68.0, FIELD_HEIGHT));
    hotkey_row.addSubview(&hotkey);
    hotkey_row.addSubview(&record_btn.view);
    for field in [&endpoint, &model, &hotkey] {
        field.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
    }
    key.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);

    let pretty_hk = format_hotkey(&config.hotkey);
    let (title, subtitle, note) = match purpose {
        Purpose::Settings => (
            "Settings",
            "Choose the model winny talks to and how it listens.",
            "Changes apply right away. Download additional dictation languages in \
             System Settings › Keyboard › Dictation."
                .to_owned(),
        ),
        Purpose::Welcome => (
            "Welcome to winny",
            "Add an API key to get started.",
            format!(
                "Press {pretty_hk} to talk, or use the menu bar icon for Apps & Settings."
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
            vec![("Language", &**language), ("Hotkey", &*hotkey_row)],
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
    let dictation = button(
        mtm,
        "Dictation…",
        rect(0.0, 0.0, 96.0, BUTTON_HEIGHT),
        || {
            let _ = open::that_detached(
                "x-apple.systempreferences:com.apple.Keyboard-Settings.extension",
            );
        },
    );
    let test = button(mtm, "Test", rect(0.0, 0.0, 72.0, BUTTON_HEIGHT), test_connection);
    let cancel = button(mtm, "Cancel", rect(0.0, 0.0, BUTTON, BUTTON_HEIGHT), || {
        stop_recording();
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
    for (view, x, w) in [
        (&dictation.view, MARGIN, 96.0),
        (&test.view, MARGIN + 104.0, 72.0),
        (&cancel.view, WIDTH - MARGIN - 2.0 * BUTTON - 10.0, BUTTON),
        (&save.view, WIDTH - MARGIN - BUTTON, BUTTON),
    ] {
        view.setControlSize(NSControlSize::Large);
        placed.push((
            Retained::into_super(Retained::into_super(view.clone())),
            x,
            top,
            w,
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
        _provider_target: provider_target,
        endpoint,
        model,
        key,
        language,
        languages,
        hotkey,
        error,
        _buttons: vec![record_btn, dictation, test, cancel, save],
        recorder: None,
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

fn provider_defaults(provider: Provider) -> (&'static str, &'static str) {
    match provider {
        Provider::Responses => (DEFAULT_ENDPOINT, DEFAULT_MODEL),
        Provider::OpenAi => (OPENAI_ENDPOINT, OPENAI_MODEL),
        Provider::Anthropic => (ANTHROPIC_ENDPOINT, ANTHROPIC_MODEL),
    }
}

fn update_placeholders() {
    OPEN.with(|open| {
        let open = open.borrow();
        let Some(controls) = open.as_ref() else {
            return;
        };
        let provider = controls
            .provider
            .titleOfSelectedItem()
            .and_then(|t| Provider::named(&t.to_string()))
            .unwrap_or_default();
        let (ep, model) = provider_defaults(provider);
        controls
            .endpoint
            .setPlaceholderString(Some(&NSString::from_str(ep)));
        controls
            .model
            .setPlaceholderString(Some(&NSString::from_str(model)));
    });
}

fn stop_recording() {
    OPEN.with(|open| {
        if let Some(controls) = open.borrow_mut().as_mut()
            && let Some(monitor) = controls.recorder.take()
        {
            // SAFETY: `monitor` was returned by `addLocalMonitorForEventsMatchingMask_handler`.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    });
}

fn start_recording() {
    stop_recording();
    OPEN.with(|open| {
        let mut open = open.borrow_mut();
        let Some(controls) = open.as_mut() else {
            return;
        };
        controls.error.setTextColor(Some(&NSColor::secondaryLabelColor()));
        controls
            .error
            .setStringValue(ns_string!("Press a modifier + key combination (Esc to cancel)…"));
        let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit passes a live local NSEvent.
            let ev = unsafe { event.as_ref() };
            let key_code = ev.keyCode();
            // Esc (53) cancels recording.
            if key_code == 53 {
                stop_recording();
                set_status("", false);
                return std::ptr::null_mut();
            }
            let flags = ev.modifierFlags();
            let mut parts: Vec<&str> = Vec::new();
            if flags.contains(NSEventModifierFlags::Control) {
                parts.push("control");
            }
            if flags.contains(NSEventModifierFlags::Option) {
                parts.push("option");
            }
            if flags.contains(NSEventModifierFlags::Shift) {
                parts.push("shift");
            }
            if flags.contains(NSEventModifierFlags::Command) {
                parts.push("command");
            }
            let key = ev
                .charactersIgnoringModifiers()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let key = key.trim().to_ascii_lowercase();
            let valid_key = key.len() == 1
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric());
            if !parts.is_empty() && valid_key {
                parts.push(&key);
                let combo = parts.join("+");
                OPEN.with(|open| {
                    if let Some(controls) = open.borrow().as_ref() {
                        controls.hotkey.setStringValue(&NSString::from_str(&combo));
                    }
                });
                stop_recording();
                set_status(&format!("Hotkey set to {}.", format_hotkey(&combo)), true);
                return std::ptr::null_mut();
            }
            event.as_ptr()
        });
        // SAFETY: the block is `'static` and removed when recording ends.
        let monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
        };
        controls.recorder = monitor;
    });
}

fn set_status(message: &str, ok: bool) {
    OPEN.with(|open| {
        if let Some(controls) = open.borrow().as_ref() {
            let color = if ok {
                NSColor::systemGreenColor()
            } else {
                NSColor::systemRedColor()
            };
            controls.error.setTextColor(Some(&color));
            controls
                .error
                .setStringValue(&NSString::from_str(message));
        }
    });
}

fn test_connection() {
    let params = OPEN.with(|open| {
        let open = open.borrow();
        let controls = open.as_ref()?;
        let provider = controls
            .provider
            .titleOfSelectedItem()
            .and_then(|t| Provider::named(&t.to_string()))
            .unwrap_or_default();
        let (default_ep, _) = provider_defaults(provider);
        let endpoint = controls.endpoint.stringValue().to_string();
        let endpoint = if endpoint.trim().is_empty() {
            default_ep.to_owned()
        } else {
            endpoint.trim().trim_end_matches('/').to_owned()
        };
        let typed_key = controls.key.stringValue().to_string();
        let api_key = if !typed_key.trim().is_empty() {
            typed_key.trim().to_owned()
        } else {
            config_file::load(&Keychain)
                .ok()
                .map(|s| s.config.api_key.expose().to_owned())
                .unwrap_or_default()
        };
        controls
            .error
            .setTextColor(Some(&NSColor::secondaryLabelColor()));
        controls
            .error
            .setStringValue(ns_string!("Testing connection…"));
        Some((provider, endpoint, api_key))
    });
    let Some((provider, endpoint, api_key)) = params else {
        return;
    };
    std::thread::spawn(move || {
        let url = format!("{endpoint}/models");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let outcome = match rt {
            Ok(rt) => rt.block_on(async {
                let client = reqwest::Client::builder()
                    .timeout(Duration::from_secs(10))
                    .build()
                    .map_err(|e| e.to_string())?;
                let mut req = client.get(&url);
                if !api_key.is_empty() {
                    match provider {
                        Provider::Anthropic => {
                            req = req
                                .header("x-api-key", &api_key)
                                .header("anthropic-version", "2023-06-01");
                        }
                        Provider::Responses | Provider::OpenAi => {
                            req = req.bearer_auth(&api_key);
                        }
                    }
                }
                let resp = req.send().await.map_err(|e| e.to_string())?;
                let code = resp.status();
                if code.is_success() {
                    Ok("Connected ✓".to_owned())
                } else {
                    Err(format!("Endpoint returned HTTP {}", code.as_u16()))
                }
            }),
            Err(e) => Err(e.to_string()),
        };
        app::on_main(move |_| match outcome {
            Ok(msg) => set_status(&msg, true),
            Err(err) => set_status(&err, false),
        });
    });
}

fn save() {
    stop_recording();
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
                if let Ok(reloaded) = config_file::load(&Keychain) {
                    app::on_main(move |app| {
                        app.reload_hotkey(reloaded.hotkey, reloaded.config.hotkey);
                    });
                }
                controls.window.close();
            }
            Err(message) => set_status(&message, false),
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
