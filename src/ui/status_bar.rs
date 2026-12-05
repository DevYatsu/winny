//! Menu bar status item for managing and launching winny's created apps.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSApplication, NSControlStateValueOff,
    NSControlStateValueOn, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::NSString;

use super::settings_window::{self, Purpose};
use super::stats_window;
use crate::app;
use crate::log::log;
use crate::tools::windows::store::WindowStore;
use crate::tools::windows::webview as custom_window;

define_class!(
    // SAFETY: NSObject has no subclassing requirements and no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyStatusBarDelegate"]
    #[ivars = ()]
    struct StatusBarDelegate;

    unsafe impl NSObjectProtocol for StatusBarDelegate {}

    unsafe impl NSMenuDelegate for StatusBarDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            let mtm = MainThreadMarker::from(self);
            populate(mtm, menu, self);
        }
    }

    impl StatusBarDelegate {
        #[unsafe(method(toggleApp:))]
        fn toggle_app(&self, sender: &NSMenuItem) {
            let Some(id) = item_id(sender) else {
                return;
            };
            if custom_window::is_open(&id) {
                custom_window::hide(&id);
            } else {
                custom_window::show_and_focus(&id);
            }
        }

        #[unsafe(method(focusApp:))]
        fn focus_app(&self, sender: &NSMenuItem) {
            if let Some(id) = item_id(sender) {
                custom_window::show_and_focus(&id);
            }
        }

        #[unsafe(method(closeApp:))]
        fn close_app(&self, sender: &NSMenuItem) {
            if let Some(id) = item_id(sender) {
                custom_window::hide(&id);
            }
        }

        #[unsafe(method(deleteApp:))]
        fn delete_app(&self, sender: &NSMenuItem) {
            let Some(id) = item_id(sender) else {
                return;
            };
            let mtm = MainThreadMarker::from(self);
            let title = WindowStore::user()
                .ok()
                .and_then(|store| store.info(&id).ok())
                .map(|info| info.title)
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| id.clone());
            if confirm_delete(mtm, &title)
                && let Err(e) = custom_window::delete_now(&id)
            {
                log!("could not delete window {id}: {e}");
            }
        }

        #[unsafe(method(resetAppData:))]
        fn reset_app_data(&self, sender: &NSMenuItem) {
            if let Some(id) = item_id(sender)
                && let Err(e) = custom_window::reset_data(&id)
            {
                log!("could not reset data for window {id}: {e}");
            }
        }

        #[unsafe(method(revertApp:))]
        fn revert_app(&self, sender: &NSMenuItem) {
            if let Some(id) = item_id(sender)
                && let Err(e) = custom_window::revert_now(&id)
            {
                log!("could not revert window {id}: {e}");
            }
        }

        #[unsafe(method(askByTyping:))]
        fn ask_by_typing(&self, _sender: &AnyObject) {
            app::on_main(|app| app.open_type_prompt());
        }

        #[unsafe(method(reopenReply:))]
        fn reopen_reply(&self, sender: &NSMenuItem) {
            if let Some(idx) = item_id(sender).and_then(|s| s.parse::<usize>().ok()) {
                app::on_main(move |app| app.reopen_reply(idx));
            }
        }

        #[unsafe(method(resetOverlayPosition:))]
        fn reset_overlay_position(&self, _sender: &AnyObject) {
            app::on_main(|app| app.reset_overlay_position());
        }

        #[unsafe(method(openStats:))]
        fn open_stats(&self, _sender: &AnyObject) {
            stats_window::open();
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: &AnyObject) {
            settings_window::open(Purpose::Settings);
        }

        #[unsafe(method(quitApp:))]
        fn quit_app(&self, _sender: &AnyObject) {
            let mtm = MainThreadMarker::from(self);
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    }
);

pub struct StatusBar {
    /// Held so the item stays in the macOS menu bar for the app's lifetime.
    _item: Retained<NSStatusItem>,
    _menu: Retained<NSMenu>,
    _delegate: Retained<StatusBarDelegate>,
}

impl StatusBar {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str("waveform"),
                Some(&NSString::from_str("winny")),
            ) {
                image.setTemplate(true);
                button.setImage(Some(&image));
            } else {
                button.setTitle(&NSString::from_str("winny"));
            }
        }

        let delegate = StatusBarDelegate::alloc(mtm).set_ivars(());
        // SAFETY: `init` is NSObject's designated initializer.
        let delegate: Retained<StatusBarDelegate> = unsafe { msg_send![super(delegate), init] };

        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        item.setMenu(Some(&menu));

        Self {
            _item: item,
            _menu: menu,
            _delegate: delegate,
        }
    }
}

fn populate(mtm: MainThreadMarker, menu: &NSMenu, target: &StatusBarDelegate) {
    menu.removeAllItems();
    menu.addItem(&make_item(
        mtm,
        "Ask by Typing…",
        Some(sel!(askByTyping:)),
        Some(target),
        None,
    ));

    let recent = app::with_app(|app| app.recent_replies()).unwrap_or_default();
    if !recent.is_empty() {
        let hist_item = make_item(mtm, "Recent Replies", None, None, None);
        let hist_menu = NSMenu::new(mtm);
        hist_menu.setAutoenablesItems(false);
        for (idx, text) in recent.iter().enumerate() {
            let preview = reply_preview(text);
            let idx_str = idx.to_string();
            hist_menu.addItem(&make_item(
                mtm,
                &preview,
                Some(sel!(reopenReply:)),
                Some(target),
                Some(&idx_str),
            ));
        }
        hist_item.setSubmenu(Some(&hist_menu));
        menu.addItem(&hist_item);
    }

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let windows = WindowStore::user()
        .map(|store| store.list())
        .unwrap_or_default();

    if windows.is_empty() {
        let empty = make_item(mtm, "No apps yet", None, None, None);
        empty.setEnabled(false);
        menu.addItem(&empty);
    } else {
        for (id, info) in &windows {
            let label = if info.title.is_empty() {
                id.as_str()
            } else {
                info.title.as_str()
            };
            let item = make_item(mtm, label, Some(sel!(toggleApp:)), Some(target), Some(id));
            item.setState(if custom_window::is_open(id) {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
            menu.addItem(&item);
        }

        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let manage_item = make_item(mtm, "Manage Apps", None, None, None);
        let manage_menu = NSMenu::new(mtm);
        manage_menu.setAutoenablesItems(false);
        for (id, info) in &windows {
            let label = if info.title.is_empty() {
                id.as_str()
            } else {
                info.title.as_str()
            };
            let open = custom_window::is_open(id);
            let app_item = make_item(mtm, label, None, None, None);
            let app_menu = NSMenu::new(mtm);
            app_menu.setAutoenablesItems(false);

            let open_item = make_item(
                mtm,
                if open { "Bring to Front" } else { "Open" },
                Some(sel!(focusApp:)),
                Some(target),
                Some(id),
            );
            app_menu.addItem(&open_item);

            let close_item = make_item(mtm, "Close", Some(sel!(closeApp:)), Some(target), Some(id));
            close_item.setEnabled(open);
            app_menu.addItem(&close_item);

            let reset_item = make_item(
                mtm,
                "Reset Saved Data",
                Some(sel!(resetAppData:)),
                Some(target),
                Some(id),
            );
            app_menu.addItem(&reset_item);

            let has_prev = WindowStore::user().is_ok_and(|store| store.has_previous(id));
            let revert_item = make_item(
                mtm,
                "Revert to Previous Version",
                Some(sel!(revertApp:)),
                Some(target),
                Some(id),
            );
            revert_item.setEnabled(has_prev);
            app_menu.addItem(&revert_item);

            app_menu.addItem(&NSMenuItem::separatorItem(mtm));

            let delete_item = make_item(
                mtm,
                "Delete…",
                Some(sel!(deleteApp:)),
                Some(target),
                Some(id),
            );
            app_menu.addItem(&delete_item);

            app_item.setSubmenu(Some(&app_menu));
            manage_menu.addItem(&app_item);
        }
        manage_item.setSubmenu(Some(&manage_menu));
        menu.addItem(&manage_item);
    }

    menu.addItem(&NSMenuItem::separatorItem(mtm));
    if app::with_app(|app| app.has_custom_overlay_position()).unwrap_or(false) {
        menu.addItem(&make_item(
            mtm,
            "Reset Overlay Position",
            Some(sel!(resetOverlayPosition:)),
            Some(target),
            None,
        ));
    }
    menu.addItem(&make_item(
        mtm,
        "Stats…",
        Some(sel!(openStats:)),
        Some(target),
        None,
    ));
    menu.addItem(&make_item(
        mtm,
        "Settings…",
        Some(sel!(openSettings:)),
        Some(target),
        None,
    ));
    menu.addItem(&make_item(
        mtm,
        "Quit winny",
        Some(sel!(quitApp:)),
        Some(target),
        None,
    ));
}

fn reply_preview(text: &str) -> String {
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(text)
        .trim();
    const MAX: usize = 48;
    if first.chars().count() <= MAX {
        first.to_owned()
    } else {
        let head: String = first.chars().take(MAX - 1).collect();
        format!("{head}…")
    }
}

fn make_item(
    mtm: MainThreadMarker,
    title: &str,
    action: Option<objc2::runtime::Sel>,
    target: Option<&StatusBarDelegate>,
    id: Option<&str>,
) -> Retained<NSMenuItem> {
    // SAFETY: plain NSMenuItem initializer with valid selectors defined on StatusBarDelegate.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(""),
        )
    };
    if let Some(target) = target {
        // SAFETY: `StatusBarDelegate` is kept alive by `StatusBar`.
        unsafe { item.setTarget(Some(target)) };
    }
    if let Some(id) = id {
        let obj = NSString::from_str(id);
        // SAFETY: `NSString` is a valid Objective-C object stored as representedObject.
        unsafe { item.setRepresentedObject(Some(&obj)) };
    }
    item
}

fn item_id(sender: &NSMenuItem) -> Option<String> {
    sender
        .representedObject()
        .and_then(|obj| obj.downcast::<NSString>().ok())
        .map(|s| s.to_string())
}

fn confirm_delete(mtm: MainThreadMarker, title: &str) -> bool {
    let application = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    application.activateIgnoringOtherApps(true);

    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str(&format!("Delete “{title}”?")));
    alert.setInformativeText(&NSString::from_str(
        "This removes the app and its saved data permanently.",
    ));
    let delete = alert.addButtonWithTitle(&NSString::from_str("Delete"));
    delete.setHasDestructiveAction(true);
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    alert.runModal() == NSAlertFirstButtonReturn
}
