//! The stats window: a native AppKit window matching `settings_window.rs`
//! that displays cumulative usage, token counts, tool activity, and workspace
//! inventory.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSApplication,
    NSBackingStoreType, NSBox, NSBoxType, NSColor, NSControlSize, NSFont, NSImage,
    NSImageSymbolConfiguration, NSImageView, NSLineBreakMode, NSTextAlignment, NSTextField,
    NSTitlePosition, NSView, NSWindow, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSString, ns_string};

use super::button::{ActionButton, button};
use super::render::rect;
use crate::config::file as config_file;
use crate::config::keychain::Keychain;
use crate::stats::{
    self, RuntimeSnapshot, Stats, format_compact, format_date, format_duration, format_latency,
    format_number,
};
use crate::tools::clipboard::{SystemClipboard, TextClipboard};
use crate::tools::memory;
use crate::tools::windows::store::WindowStore;

const WIDTH: f64 = 520.0;
const MARGIN: f64 = 24.0;
/// The transparent title bar sits over the content.
const TITLEBAR: f64 = 12.0;
const HEADER_SYMBOL: f64 = 44.0;
const TITLE_POINTS: f64 = 20.0;
const ROW: f64 = 32.0;
const ROW_INSET: f64 = 14.0;
const SECTION_GAP: f64 = 16.0;
const CARD_RADIUS: f64 = 10.0;
const BUTTON_HEIGHT: f64 = 28.0;
const STATUS_HEIGHT: f64 = 18.0;

struct Controls {
    window: Retained<NSWindow>,
    status: Retained<NSTextField>,
    _buttons: Vec<ActionButton>,
}

thread_local! {
    static OPEN: RefCell<Option<Controls>> = const { RefCell::new(None) };
}

/// Shows or refreshes the stats window on the main thread.
pub fn open() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let stats = stats::snapshot();
    let runtime = collect_runtime();
    let controls = build(mtm, &stats, &runtime);
    let application = NSApplication::sharedApplication(mtm);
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

/// Builds the stats window off-screen for visual checks.
pub fn preview(
    mtm: MainThreadMarker,
    stats: &Stats,
    runtime: &RuntimeSnapshot,
) -> Retained<NSWindow> {
    build(mtm, stats, runtime).window
}

fn collect_runtime() -> RuntimeSnapshot {
    let (active_provider, active_model) = match config_file::load(&Keychain) {
        Ok(settings) => (
            settings.config.provider.name().to_owned(),
            settings.config.model,
        ),
        Err(_) => (String::new(), String::new()),
    };
    let custom_apps = WindowStore::user()
        .map(|store| store.list().len())
        .unwrap_or(0);
    RuntimeSnapshot {
        uptime_secs: stats::uptime_secs(),
        active_provider,
        active_model,
        custom_apps,
        memory_entries: memory::count(),
    }
}

fn build(mtm: MainThreadMarker, stats: &Stats, runtime: &RuntimeSnapshot) -> Controls {
    let subtitle = match stats.started_at_unix {
        Some(ts) => format!(
            "Tracking since {} · Uptime {}",
            format_date(ts),
            format_duration(runtime.uptime_secs)
        ),
        None => format!(
            "No activity recorded yet · Uptime {}",
            format_duration(runtime.uptime_secs)
        ),
    };

    let activity_rows = vec![
        (
            "Sessions".to_owned(),
            format!(
                "{}  ({} voice · {} typed)",
                format_number(stats.total_sessions()),
                format_number(stats.sessions_voice),
                format_number(stats.sessions_typed)
            ),
        ),
        ("Follow-ups".to_owned(), format_number(stats.follow_ups)),
        (
            "Outcomes".to_owned(),
            format!(
                "{} replies · {} errors · {} cancelled",
                format_number(stats.replies_completed),
                format_number(stats.errors),
                format_number(stats.cancelled)
            ),
        ),
        (
            "Avg. first response".to_owned(),
            stats
                .avg_first_response_ms()
                .map(format_latency)
                .unwrap_or_else(|| "—".to_owned()),
        ),
    ];

    let mut token_rows = vec![
        ("Model turns".to_owned(), format_number(stats.model_turns)),
        (
            "Total tokens".to_owned(),
            format_number(stats.total_tokens()),
        ),
        (
            "Input / Output".to_owned(),
            format!(
                "{} in · {} out",
                format_number(stats.input_tokens),
                format_number(stats.output_tokens)
            ),
        ),
        (
            "Prompt cache".to_owned(),
            format!(
                "{} read · {} write",
                format_number(stats.cache_read_tokens),
                format_number(stats.cache_write_tokens)
            ),
        ),
    ];
    for (model, m) in stats.top_models(3) {
        token_rows.push((
            model.to_owned(),
            format!(
                "{} turns · {} tok",
                format_number(m.turns),
                format_compact(m.total_tokens())
            ),
        ));
    }

    let mut tool_rows = vec![(
        "Tool calls".to_owned(),
        format!(
            "{}  ({} ok · {} err · {} rejected)",
            format_number(stats.total_tool_calls()),
            format_number(stats.tool_calls_ok),
            format_number(stats.tool_calls_error),
            format_number(stats.tool_calls_rejected)
        ),
    )];
    for (name, t) in stats.top_tools(4) {
        let value = if t.errors > 0 {
            format!("{} calls ({} err)", format_number(t.calls), t.errors)
        } else {
            format!("{} calls", format_number(t.calls))
        };
        tool_rows.push((name.to_owned(), value));
    }

    let active_model_label = if runtime.active_model.is_empty() {
        "Not configured".to_owned()
    } else {
        format!("{} / {}", runtime.active_provider, runtime.active_model)
    };
    let workspace_rows = vec![
        ("Active model".to_owned(), active_model_label),
        (
            "Custom apps".to_owned(),
            format_number(runtime.custom_apps as u64),
        ),
        (
            "Saved memories".to_owned(),
            format_number(runtime.memory_entries as u64),
        ),
    ];

    let sections: [(&str, Vec<(String, String)>); 4] = [
        ("Activity", activity_rows),
        ("Model & Tokens", token_rows),
        ("Tools", tool_rows),
        ("Workspace", workspace_rows),
    ];

    // Laid out top to bottom, then flipped into AppKit's bottom-up frames.
    let mut placed: Vec<(Retained<NSView>, f64, f64, f64, f64)> = Vec::new();
    let mut top = MARGIN + TITLEBAR;

    let sym = symbol(mtm, "chart.bar.xaxis", HEADER_SYMBOL);
    placed.push((sym, MARGIN, top, HEADER_SYMBOL, HEADER_SYMBOL));
    let text_x = MARGIN + HEADER_SYMBOL + 12.0;
    let heading = styled(
        mtm,
        "Stats",
        NSFont::boldSystemFontOfSize(TITLE_POINTS),
        None,
        NSTextAlignment::Left,
    );
    placed.push((heading, text_x, top + 2.0, WIDTH - text_x - MARGIN, 24.0));
    let sub = styled(
        mtm,
        &subtitle,
        NSFont::systemFontOfSize(NSFont::systemFontSize()),
        Some(&NSColor::secondaryLabelColor()),
        NSTextAlignment::Left,
    );
    placed.push((sub, text_x, top + 26.0, WIDTH - text_x - MARGIN, 18.0));
    top += HEADER_SYMBOL + 20.0;

    let inner = WIDTH - 2.0 * MARGIN;
    // SAFETY: reading immutable AppKit font weight constants.
    let semibold = unsafe { objc2_app_kit::NSFontWeightSemibold };
    let regular = unsafe { objc2_app_kit::NSFontWeightRegular };
    let value_font =
        NSFont::monospacedDigitSystemFontOfSize_weight(NSFont::systemFontSize(), regular);
    let label_width = 165.0;
    let value_width = inner - 2.0 * ROW_INSET - label_width - 12.0;

    for (name, rows) in &sections {
        let caption = styled(
            mtm,
            name,
            NSFont::systemFontOfSize_weight(NSFont::systemFontSize(), semibold),
            None,
            NSTextAlignment::Left,
        );
        placed.push((caption, MARGIN + 4.0, top, inner, 18.0));
        top += 22.0;

        let group = card(mtm);
        let height = rows.len() as f64 * ROW;
        placed.push((Retained::into_super(group), MARGIN, top, inner, height));

        for (i, (label, value)) in rows.iter().enumerate() {
            let row_top = top + i as f64 * ROW;
            let key_view = styled(
                mtm,
                label,
                NSFont::systemFontOfSize(NSFont::systemFontSize()),
                None,
                NSTextAlignment::Left,
            );
            placed.push((
                key_view,
                MARGIN + ROW_INSET,
                row_top + (ROW - 17.0) / 2.0,
                label_width,
                17.0,
            ));
            let val_view = styled(
                mtm,
                value,
                value_font.clone(),
                Some(&NSColor::secondaryLabelColor()),
                NSTextAlignment::Right,
            );
            placed.push((
                val_view,
                WIDTH - MARGIN - ROW_INSET - value_width,
                row_top + (ROW - 17.0) / 2.0,
                value_width,
                17.0,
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

    let status = NSTextField::labelWithString(ns_string!(""), mtm);
    status.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    status.setTextColor(Some(&NSColor::secondaryLabelColor()));
    placed.push((
        Retained::into_super(Retained::into_super(status.clone())),
        MARGIN + 4.0,
        top - 8.0,
        inner - 8.0,
        STATUS_HEIGHT,
    ));
    top += STATUS_HEIGHT;

    let reset_btn = button(
        mtm,
        "Reset…",
        rect(0.0, 0.0, 82.0, BUTTON_HEIGHT),
        reset_stats,
    );
    let refresh_btn = button(mtm, "Refresh", rect(0.0, 0.0, 82.0, BUTTON_HEIGHT), open);
    let copy_btn = button(
        mtm,
        "Copy",
        rect(0.0, 0.0, 72.0, BUTTON_HEIGHT),
        copy_summary,
    );
    let done_btn = button(mtm, "Done", rect(0.0, 0.0, 82.0, BUTTON_HEIGHT), close);
    done_btn.view.setKeyEquivalent(ns_string!("\r"));
    // Hidden Esc cancel shortcut on Refresh/Copy? Bind Esc directly on a close
    // button or handle via keyEquivalent — keep Done as default Return and add
    // Esc via reset/close? Settings uses Cancel with `\u{1b}`; here Done is the
    // only close button, so let's keep Return on Done.
    for (view, x, w) in [
        (&reset_btn.view, MARGIN, 82.0),
        (
            &refresh_btn.view,
            WIDTH - MARGIN - 82.0 - 10.0 - 72.0 - 10.0 - 82.0,
            82.0,
        ),
        (&copy_btn.view, WIDTH - MARGIN - 82.0 - 10.0 - 72.0, 72.0),
        (&done_btn.view, WIDTH - MARGIN - 82.0, 82.0),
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
    window.setTitle(ns_string!("Stats"));
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitlebarAppearsTransparent(true);
    window.setMovableByWindowBackground(true);

    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, height));
    for (view, x, top, width, tall) in &placed {
        view.setFrame(rect(*x, height - top - tall, *width, *tall));
        content.addSubview(view);
    }
    window.setContentView(Some(&content));

    Controls {
        window,
        status,
        _buttons: vec![reset_btn, refresh_btn, copy_btn, done_btn],
    }
}

fn close() {
    OPEN.with(|open| {
        if let Some(controls) = open.borrow().as_ref() {
            controls.window.close();
        }
    });
}

fn copy_summary() {
    let text = stats::snapshot().summary_text(&collect_runtime());
    let message = match SystemClipboard.write(&text) {
        Ok(()) => "Copied stats summary to clipboard.",
        Err(_) => "Could not copy to clipboard.",
    };
    OPEN.with(|open| {
        if let Some(controls) = open.borrow().as_ref() {
            controls.status.setStringValue(&NSString::from_str(message));
        }
    });
}

fn reset_stats() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(ns_string!("Reset all winny stats?"));
    alert.setInformativeText(ns_string!(
        "This clears session counts, token totals, latency, and tool history permanently."
    ));
    let confirm = alert.addButtonWithTitle(ns_string!("Reset"));
    confirm.setHasDestructiveAction(true);
    alert.addButtonWithTitle(ns_string!("Cancel"));
    if alert.runModal() == NSAlertFirstButtonReturn {
        stats::reset();
        open();
    }
}

fn styled(
    mtm: MainThreadMarker,
    text: &str,
    font: Retained<NSFont>,
    color: Option<&NSColor>,
    alignment: NSTextAlignment,
) -> Retained<NSView> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(&font));
    field.setTextColor(Some(color.unwrap_or(&NSColor::labelColor())));
    field.setAlignment(alignment);
    field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    Retained::into_super(Retained::into_super(field))
}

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
