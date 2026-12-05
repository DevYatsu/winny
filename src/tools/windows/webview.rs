//! The user's own windows: pages the model writes, shown in a web view.
//!
//! A page can reach nothing outside itself. Its policy blocks every load, the
//! navigation delegate refuses to leave the page, and there is no UI delegate,
//! so `window.open` does nothing. Its only way out is `winny.save`, which
//! stores JSON in the window's own folder.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBackingStoreType,
    NSColor, NSEventType, NSFloatingWindowLevel, NSImage, NSNormalWindowLevel,
    NSRunningApplication, NSWindow, NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{
    NSBundle, NSData, NSDataBase64DecodingOptions, NSNotification, NSSize, NSString, NSTimer,
};
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKScriptMessage,
    WKScriptMessageHandler, WKUserContentController, WKUserScript, WKUserScriptInjectionTime,
    WKWebView, WKWebViewConfiguration,
};
use serde_json::{Value, json};

use super::store::WindowStore;
use super::{self as windows, HostAction, MAX_PAGE, WindowChrome, WindowInfo};
use crate::app;
use crate::llm::BoxFuture;
use crate::log::log;
use crate::tools::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::ui::render::rect;
use crate::ui::settings_window;

/// The name pages post their data to.
const BRIDGE: &str = "winny";
/// The name borderless pages post to when their hover close pill is clicked.
const CLOSE_BRIDGE: &str = "winnyClose";
/// The name pages post to when dragging a non-interactive region of the window.
const DRAG_BRIDGE: &str = "winnyDrag";
/// The name pages post their rendered PNG Dock icon (base64) to.
const ICON_BRIDGE: &str = "winnyIcon";
const HOST_POLL_SECONDS: f64 = 0.15;
const DEFAULT_WIDTH: u32 = 420;
const DEFAULT_HEIGHT: u32 = 520;
const BORDERLESS_RADIUS: f64 = 14.0;

static IS_HOST_PROCESS: AtomicBool = AtomicBool::new(false);

define_class!(
    // SAFETY: NSWindow allows subclassing, and the class has no `Drop`.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyCustomWindow"]
    #[ivars = ()]
    struct CustomWindow;

    impl CustomWindow {
        // Borderless windows refuse key status by default; override so typing
        // and Cmd+W still work in borderless widgets.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            true
        }

        // Borderless windows lack NSWindowStyleMask::Closable, so AppKit's
        // default `performClose:` beeps instead of closing on Cmd+W.
        #[unsafe(method(performClose:))]
        fn perform_close(&self, _sender: Option<&objc2::runtime::AnyObject>) {
            self.close();
        }
    }
);

pub struct PageIvars {
    id: String,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyPageDelegate"]
    #[ivars = PageIvars]
    struct PageDelegate;

    unsafe impl NSObjectProtocol for PageDelegate {}

    unsafe impl NSWindowDelegate for PageDelegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            let id = self.ivars().id.clone();
            if let Ok(store) = WindowStore::user() {
                // A deleted window has no record left to update.
                let _ = store.set_open(&id, false);
            }
            // The map may be borrowed by whoever closed the window.
            DispatchQueue::main().exec_async(move || forget(&id));
        }
    }

    unsafe impl WKNavigationDelegate for PageDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _web: &WKWebView,
            action: &WKNavigationAction,
            decide: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // SAFETY: reading the request of a live navigation action.
            let url = unsafe { action.request() }
                .URL()
                .and_then(|url| url.absoluteString())
                .map(|url| url.to_string())
                .unwrap_or_default();
            // The page itself, and jumps within it, load as about:blank.
            if url.starts_with("about:blank") {
                decide.call((WKNavigationActionPolicy::Allow,));
            } else {
                log!(
                    "window {}: blocked a navigation away from the page",
                    self.ivars().id
                );
                decide.call((WKNavigationActionPolicy::Cancel,));
            }
        }
    }

    unsafe impl WKScriptMessageHandler for PageDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            let id = self.ivars().id.clone();
            // SAFETY: reading the name of a live message.
            let name = unsafe { message.name() }.to_string();
            if name == CLOSE_BRIDGE {
                DispatchQueue::main().exec_async(move || hide_in_process(&id));
                return;
            }
            if name == DRAG_BRIDGE {
                start_drag(&id);
                return;
            }
            if name == ICON_BRIDGE {
                // SAFETY: reading the body of a live message.
                let body = unsafe { message.body() };
                if let Some(base64) = body.downcast_ref::<NSString>().map(|s| s.to_string()) {
                    apply_dock_icon(&base64);
                }
                return;
            }
            // SAFETY: reading the body of a live message.
            let body = unsafe { message.body() };
            let Some(text) = body.downcast_ref::<NSString>().map(|s| s.to_string()) else {
                return;
            };
            if let Err(e) = WindowStore::user().and_then(|store| store.save_data(&id, &text)) {
                log!("window {id}: could not keep its data: {e}");
            }
        }
    }
);

struct HostAppIvars {
    id: String,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyHostAppDelegate"]
    #[ivars = HostAppIvars]
    struct HostAppDelegate;

    unsafe impl NSObjectProtocol for HostAppDelegate {}

    unsafe impl NSApplicationDelegate for HostAppDelegate {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_reopen(&self, _sender: &NSApplication, has_visible: bool) -> bool {
            if !has_visible {
                show_in_process(&self.ivars().id, true);
            }
            true
        }
    }
);

struct Page {
    window: Retained<CustomWindow>,
    web: Retained<WKWebView>,
    /// Held here: the window and the web view keep their delegates weakly.
    _delegate: Retained<PageDelegate>,
}

thread_local! {
    static PAGES: RefCell<HashMap<String, Page>> = RefCell::new(HashMap::new());
    static HOST_CHILDREN: RefCell<HashMap<String, Child>> = RefCell::new(HashMap::new());
}

fn forget(id: &str) {
    if let Some(page) = PAGES.with(|pages| pages.borrow_mut().remove(id)) {
        // The content controller holds the handler strongly: let it go.
        // SAFETY: removing a handler this module added.
        unsafe {
            let controller = page.web.configuration().userContentController();
            controller.removeScriptMessageHandlerForName(&NSString::from_str(BRIDGE));
            controller.removeScriptMessageHandlerForName(&NSString::from_str(CLOSE_BRIDGE));
            controller.removeScriptMessageHandlerForName(&NSString::from_str(DRAG_BRIDGE));
            controller.removeScriptMessageHandlerForName(&NSString::from_str(ICON_BRIDGE));
        }
    }
}

/// Reads `WinnyWindowId` from the enclosing `.app` bundle's `Info.plist`, if
/// macOS launched one of winny's generated app bundles directly (e.g. from the Dock).
pub fn bundle_window_id() -> Option<String> {
    let key = NSString::from_str("WinnyWindowId");
    let value = NSBundle::mainBundle().objectForInfoDictionaryKey(&key)?;
    let id = value.downcast::<NSString>().ok()?.to_string();
    windows::check_id(&id).ok()?;
    Some(id)
}

/// Runs a dedicated lightweight macOS app process for a single custom window so
/// it gets its own Dock icon (rendered on the fly from its HTML) and stays in
/// the Dock once opened until quit or deleted.
pub fn run_app_host(id: &str, focus: bool) -> ! {
    IS_HOST_PROCESS.store(true, Ordering::SeqCst);
    let mtm = MainThreadMarker::new().expect("run_app_host must run on the main thread");
    let application = NSApplication::sharedApplication(mtm);
    application.setActivationPolicy(NSApplicationActivationPolicy::Regular);

    let delegate = HostAppDelegate::alloc(mtm).set_ivars(HostAppIvars { id: id.to_owned() });
    // SAFETY: `init` is NSObject's designated initializer.
    let delegate: Retained<HostAppDelegate> = unsafe { msg_send![super(delegate), init] };
    application.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

    let initial_seq = WindowStore::user()
        .ok()
        .and_then(|store| store.read_command(id))
        .map_or(0, |cmd| cmd.seq);
    let last_seq = Cell::new(initial_seq);
    let watched_id = id.to_owned();

    show_in_process(id, focus);

    let poll = RcBlock::new(move |_| {
        let Ok(store) = WindowStore::user() else {
            return;
        };
        if !store.exists(&watched_id) {
            if let Some(mtm) = MainThreadMarker::new() {
                NSApplication::sharedApplication(mtm).terminate(None);
            }
            return;
        }
        let Some(cmd) = store.read_command(&watched_id) else {
            return;
        };
        if cmd.seq <= last_seq.get() {
            return;
        }
        last_seq.set(cmd.seq);
        match cmd.action {
            HostAction::Show => {
                show_in_process(&watched_id, false);
                if let (Some(w), Some(h)) = (cmd.width, cmd.height) {
                    resize_in_process(&watched_id, w, h);
                }
            }
            HostAction::Focus => {
                show_in_process(&watched_id, true);
                if let (Some(w), Some(h)) = (cmd.width, cmd.height) {
                    resize_in_process(&watched_id, w, h);
                }
            }
            HostAction::Reload => {
                if PAGES.with(|pages| pages.borrow().contains_key(&watched_id)) {
                    show_in_process(&watched_id, false);
                }
            }
            HostAction::Hide => hide_in_process(&watched_id),
            HostAction::Quit => {
                if let Some(mtm) = MainThreadMarker::new() {
                    NSApplication::sharedApplication(mtm).terminate(None);
                }
            }
        }
    });
    // SAFETY: the timer runs on the main run loop while `application.run()` executes.
    let _timer = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_repeats_block(HOST_POLL_SECONDS, true, &poll)
    };
    application.run();
    std::process::exit(0);
}

fn use_host_process() -> bool {
    if IS_HOST_PROCESS.load(Ordering::Relaxed) {
        return false;
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_os_string()))
        .is_some_and(|stem| stem == "winny" || stem == "winny-app")
}

fn is_host_running(id: &str) -> bool {
    let child_alive = HOST_CHILDREN.with(|children| {
        let mut children = children.borrow_mut();
        let Some(child) = children.get_mut(id) else {
            return false;
        };
        // `try_wait` both reaps exited children (preventing zombies that would
        // fool `kill(pid, 0)`) and reports whether the process is still alive.
        match child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) | Err(_) => {
                children.remove(id);
                false
            }
        }
    });
    if child_alive {
        return true;
    }
    let bid = NSString::from_str(&windows::bundle_id(id));
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&bid)
        .iter()
        .any(|app| !app.isTerminated())
}

fn apply_dock_icon(base64: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(data) = NSData::initWithBase64EncodedString_options(
        NSData::alloc(),
        &NSString::from_str(base64),
        NSDataBase64DecodingOptions::IgnoreUnknownCharacters,
    ) else {
        return;
    };
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    // SAFETY: setting the application Dock icon on the main thread with a valid NSImage.
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
}

/// Shows the window with its latest page, opening it if needed. The app is not
/// activated, so the conversation keeps the user's attention and keyboard.
pub fn show(id: &str) {
    show_with_size(id, false, None);
}

/// Opens (or brings forward) the window and activates it so the user can
/// interact with it immediately from the menu bar.
pub fn show_and_focus(id: &str) {
    show_with_size(id, true, None);
}

fn show_with_size(id: &str, focus: bool, size: Option<(u32, u32)>) {
    if !use_host_process() {
        show_in_process(id, focus);
        if let Some((width, height)) = size {
            resize_in_process(id, width, height);
        }
        return;
    }
    let Ok(store) = WindowStore::user() else {
        return;
    };
    let Ok(info) = store.info(id) else {
        return log!("window {id} cannot be read");
    };
    let Ok(exe) = std::env::current_exe() else {
        return log!("cannot locate winny executable for window {id}");
    };
    let bundle_exec = match store.ensure_bundle(id, &info.title, &exe) {
        Ok(path) => path,
        Err(e) => return log!("window {id}: could not prepare app bundle: {e}"),
    };
    if is_host_running(id) {
        let action = if focus {
            HostAction::Focus
        } else {
            HostAction::Show
        };
        if let Err(e) = store.send_command(id, action, size) {
            log!("window {id}: could not notify app host: {e}");
        }
    } else {
        let mut cmd = Command::new(&bundle_exec);
        cmd.arg("--window").arg(id);
        if focus {
            cmd.arg("--focus");
        }
        match cmd.spawn() {
            Ok(child) => {
                HOST_CHILDREN.with(|children| {
                    children.borrow_mut().insert(id.to_owned(), child);
                });
            }
            Err(e) => log!("window {id}: could not launch app host: {e}"),
        }
    }
}

/// Whether the window is currently open on screen.
pub fn is_open(id: &str) -> bool {
    if !use_host_process() {
        return PAGES.with(|pages| pages.borrow().contains_key(id));
    }
    is_host_running(id)
        && WindowStore::user()
            .ok()
            .and_then(|store| store.info(id).ok())
            .is_some_and(|info| info.open)
}

fn show_in_process(id: &str, focus: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Ok(store) = WindowStore::user() else {
        return;
    };
    let (Ok(info), Ok(page)) = (store.info(id), store.page(id)) else {
        return log!("window {id} cannot be read");
    };
    let data = store.data(id);
    let window = PAGES.with(|pages| {
        let mut pages = pages.borrow_mut();
        let entry = pages
            .entry(id.to_owned())
            .or_insert_with(|| open_page(mtm, id, &info));
        apply_design(&entry.window, &entry.web, &info);
        entry.window.setTitle(&NSString::from_str(&info.title));
        load(&entry.web, &page, data.as_deref(), info.chrome);
        entry.window.clone()
    });
    if focus {
        let application = NSApplication::sharedApplication(mtm);
        // The cooperative `activate` may be refused while transitioning from accessory.
        #[allow(deprecated)]
        application.activateIgnoringOtherApps(true);
        window.makeKeyAndOrderFront(None);
    } else {
        window.orderFrontRegardless();
    }
    let _ = store.set_open(id, true);
}

fn quit_host(id: &str) {
    if use_host_process() {
        if let Ok(store) = WindowStore::user() {
            let _ = store.send_command(id, HostAction::Quit, None);
        }
        let bid = NSString::from_str(&windows::bundle_id(id));
        for app in NSRunningApplication::runningApplicationsWithBundleIdentifier(&bid) {
            app.terminate();
        }
        HOST_CHILDREN.with(|children| {
            if let Some(mut child) = children.borrow_mut().remove(id) {
                let _ = child.try_wait();
            }
        });
    } else {
        hide_in_process(id);
    }
}

/// Deletes a window from disk and closes/quits its host if running.
pub fn delete_now(id: &str) -> Result<(), String> {
    let store = WindowStore::user()?;
    quit_host(id);
    store.delete(id)?;
    Ok(())
}

/// Clears a window's saved JSON data and reloads it if currently open.
pub fn reset_data(id: &str) -> Result<(), String> {
    let store = WindowStore::user()?;
    store.clear_data(id)?;
    if is_open(id) {
        if use_host_process() {
            let _ = store.send_command(id, HostAction::Reload, None);
        } else {
            show_in_process(id, false);
        }
    }
    Ok(())
}

/// Restores a window to its previous saved version and reloads it on screen.
pub fn revert_now(id: &str) -> Result<(), String> {
    let store = WindowStore::user()?;
    store.revert(id)?;
    show(id);
    Ok(())
}

/// Resizes the window's content, when the model asked for a size.
pub fn resize(id: &str, width: u32, height: u32) {
    if !use_host_process() {
        resize_in_process(id, width, height);
    }
}

fn resize_in_process(id: &str, width: u32, height: u32) {
    PAGES.with(|pages| {
        if let Some(page) = pages.borrow().get(id) {
            page.window
                .setContentSize(NSSize::new(f64::from(width), f64::from(height)));
        }
    });
}

/// Starts a native AppKit window drag for the live mouse event.
fn start_drag(id: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(event) = NSApplication::sharedApplication(mtm).currentEvent() else {
        return;
    };
    if !matches!(
        event.r#type(),
        NSEventType::LeftMouseDown | NSEventType::LeftMouseDragged
    ) {
        return;
    }
    // Clone and release the RefCell borrow before performWindowDragWithEvent runs
    // its nested modal tracking loop.
    let window = PAGES.with(|pages| pages.borrow().get(id).map(|page| page.window.clone()));
    if let Some(window) = window {
        window.performWindowDragWithEvent(&event);
    }
}

/// Closes the window if it is open (keeping its Dock icon alive in the host).
pub fn hide(id: &str) {
    if !use_host_process() {
        hide_in_process(id);
        return;
    }
    if is_host_running(id)
        && let Ok(store) = WindowStore::user()
    {
        let _ = store.send_command(id, HostAction::Hide, None);
    }
}

fn hide_in_process(id: &str) {
    let window = PAGES.with(|pages| pages.borrow().get(id).map(|page| page.window.clone()));
    if let Some(window) = window {
        window.close();
    }
}

/// Reopens the windows that were open when winny last quit.
pub fn restore() {
    let Ok(store) = WindowStore::user() else {
        return;
    };
    for (id, info) in store.list() {
        if info.open {
            show(&id);
        }
    }
}

fn style_mask(info: &WindowInfo) -> NSWindowStyleMask {
    let mut mask = match info.chrome {
        WindowChrome::Integrated => {
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::FullSizeContentView
        }
        WindowChrome::Borderless => NSWindowStyleMask::Borderless,
        WindowChrome::Standard => {
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
        }
    };
    if info.resizable {
        mask |= NSWindowStyleMask::Resizable;
    }
    mask
}

fn apply_design(window: &NSWindow, web: &WKWebView, info: &WindowInfo) {
    window.setStyleMask(style_mask(info));
    window.setMovable(true);
    window.setMovableByWindowBackground(true);
    window.setHasShadow(true);
    match info.chrome {
        WindowChrome::Integrated => {
            window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
            window.setTitlebarAppearsTransparent(true);
            window.setOpaque(true);
            window.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
            if let Some(layer) = web.layer() {
                layer.setCornerRadius(0.0);
                layer.setMasksToBounds(false);
            }
        }
        WindowChrome::Borderless => {
            window.setOpaque(false);
            window.setBackgroundColor(Some(&NSColor::clearColor()));
            web.setWantsLayer(true);
            if let Some(layer) = web.layer() {
                layer.setCornerRadius(BORDERLESS_RADIUS);
                layer.setMasksToBounds(true);
            }
        }
        WindowChrome::Standard => {
            window.setTitleVisibility(NSWindowTitleVisibility::Visible);
            window.setTitlebarAppearsTransparent(false);
            window.setOpaque(true);
            window.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
            if let Some(layer) = web.layer() {
                layer.setCornerRadius(0.0);
                layer.setMasksToBounds(false);
            }
        }
    }
    window.setLevel(if info.floating {
        NSFloatingWindowLevel
    } else {
        NSNormalWindowLevel
    });
}

fn open_page(mtm: MainThreadMarker, id: &str, info: &WindowInfo) -> Page {
    let frame = rect(0.0, 0.0, f64::from(info.width), f64::from(info.height));
    let this = CustomWindow::alloc(mtm).set_ivars(());
    let style = style_mask(info);
    // SAFETY: designated initializer of NSWindow.
    let window: Retained<CustomWindow> = unsafe {
        msg_send![
            super(this),
            initWithContentRect: frame,
            styleMask: style,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    // SAFETY: `Retained` owns the window, so AppKit must not release it.
    unsafe { window.setReleasedWhenClosed(false) };
    // Include borderless apps in the Dock's window list as well.
    window.setExcludedFromWindowsMenu(false);
    window.center();
    // AppKit remembers where the user put it, across launches.
    window.setFrameAutosaveName(&NSString::from_str(&format!("winny.window.{id}")));

    let delegate = PageDelegate::alloc(mtm).set_ivars(PageIvars { id: id.to_owned() });
    // SAFETY: `init` is NSObject's designated initializer.
    let delegate: Retained<PageDelegate> = unsafe { msg_send![super(delegate), init] };
    // SAFETY: standard WebKit configuration; the handler outlives the page.
    let web = unsafe {
        let configuration = WKWebViewConfiguration::new(mtm);
        let controller = configuration.userContentController();
        controller.addScriptMessageHandler_name(
            ProtocolObject::from_ref(&*delegate),
            &NSString::from_str(BRIDGE),
        );
        controller.addScriptMessageHandler_name(
            ProtocolObject::from_ref(&*delegate),
            &NSString::from_str(CLOSE_BRIDGE),
        );
        controller.addScriptMessageHandler_name(
            ProtocolObject::from_ref(&*delegate),
            &NSString::from_str(DRAG_BRIDGE),
        );
        controller.addScriptMessageHandler_name(
            ProtocolObject::from_ref(&*delegate),
            &NSString::from_str(ICON_BRIDGE),
        );
        let web =
            WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &configuration);
        web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        web
    };
    window.setContentView(Some(&web));
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    apply_design(&window, &web, info);
    // Pages with text fields need copy and paste.
    settings_window::install_edit_menu(mtm);
    Page {
        window,
        web,
        _delegate: delegate,
    }
}

fn load(web: &WKWebView, page: &str, data: Option<&str>, chrome: WindowChrome) {
    // SAFETY: replacing scripts and loading a string are plain WebKit calls.
    unsafe {
        let controller = web.configuration().userContentController();
        controller.removeAllUserScripts();
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(MainThreadMarker::from(web)),
            &NSString::from_str(&windows::bridge(data)),
            WKUserScriptInjectionTime::AtDocumentStart,
            true,
        );
        controller.addUserScript(&script);
        // No base URL: the page has no origin to reach files or the network.
        web.loadHTMLString_baseURL(&NSString::from_str(&windows::document(page, chrome)), None);
    }
}

fn id_of(arguments: &Value) -> &str {
    arguments["id"].as_str().unwrap_or_default()
}

fn store() -> Result<WindowStore, ToolResult> {
    WindowStore::user().map_err(|e| ToolResult::error("no_store", e))
}

fn declaration(risk: Risk, approval: bool, untrusted: bool, cap: usize) -> Declaration {
    Declaration {
        risk,
        permissions: &[],
        timeout: Duration::from_secs(10),
        output_cap: cap,
        always_needs_approval: approval,
        reads_untrusted: untrusted,
    }
}

const ID: &str = "Window name: lowercase letters, digits and dashes, such as pomodoro-timer";

/// Lists the user's windows.
pub struct ListWindows;

impl Tool for ListWindows {
    fn name(&self) -> &'static str {
        "list_windows"
    }

    fn description(&self) -> &'static str {
        "List the windows the user had you build, with their titles and whether they are open."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn declaration(&self) -> Declaration {
        // Window metadata is created and managed solely by the model.
        declaration(Risk::Read, false, false, 8 * 1024)
    }

    fn preview(&self, _arguments: &Value) -> Preview {
        Preview {
            title: "List windows".into(),
            input: String::new(),
        }
    }

    fn execute(&self, _arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async {
            let store = match store() {
                Ok(store) => store,
                Err(error) => return error,
            };
            let all: Vec<Value> = store
                .list()
                .into_iter()
                .map(|(id, info)| {
                    json!({
                        "id": id,
                        "title": info.title,
                        "open": info.open,
                        "chrome": info.chrome,
                        "floating": info.floating,
                        "resizable": info.resizable,
                    })
                })
                .collect();
            ToolResult::ok(Value::Array(all).to_string())
        })
    }
}

/// Reads a window's page, to edit it.
pub struct ReadWindow;

impl Tool for ReadWindow {
    fn name(&self) -> &'static str {
        "read_window"
    }

    fn description(&self) -> &'static str {
        "Read the HTML of one of the user's windows exactly as stored, before editing it."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"id": {"type": "string", "maxLength": 40, "description": ID}},
            "required": ["id"],
        })
    }

    fn declaration(&self) -> Declaration {
        // The HTML page is managed solely by the model (data.json is not read here).
        declaration(Risk::Read, false, false, MAX_PAGE * 4 + 1024)
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: "Read window".into(),
            input: id_of(arguments).into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let store = match store() {
                Ok(store) => store,
                Err(error) => return error,
            };
            match store.page(id_of(&arguments)) {
                Ok(page) => ToolResult::ok(page),
                Err(e) => ToolResult::error("no_window", e),
            }
        })
    }
}

/// Creates a window or replaces its whole page, and shows it.
pub struct WriteWindow;

impl Tool for WriteWindow {
    fn name(&self) -> &'static str {
        "write_window"
    }

    fn description(&self) -> &'static str {
        "Create or replace a persistent native-style Mac app/widget as a single self-contained \
         HTML page with inline CSS/JS (no network or external assets; use CSS/inline SVG, \
         -apple-system font, prefers-color-scheme light/dark). Always include a custom square \
         app icon in <head> via <link rel=\"icon\" href=\"data:image/svg+xml,...\"> so its macOS \
         Dock icon is generated on the fly (or update dynamically with window.winny.setIcon(svg)). \
         Always default to chrome: integrated (shows the 3 macOS traffic-light buttons at the \
         top-left and is draggable by default; pad top with var(--winny-top-inset) so controls \
         clear the traffic lights). Use borderless only if the user explicitly asks for no window \
         buttons/frame, or standard for a classic separate title bar. Persist JSON state via \
         window.winny.data and window.winny.save(val). Keep compact; use edit_window for small \
         changes."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "maxLength": 40, "description": ID},
                "title": {"type": "string", "maxLength": 60},
                "html": {"type": "string", "maxLength": MAX_PAGE},
                "width": {"type": "integer", "description": "200-1600 pt"},
                "height": {"type": "integer", "description": "200-1600 pt"},
                "chrome": {
                    "type": "string",
                    "enum": ["integrated", "borderless", "standard"],
                    "description": "Default integrated (macOS 3 traffic-light buttons at top-left, draggable); use borderless only if user explicitly asks for no window buttons"
                },
                "floating": {
                    "type": "boolean",
                    "description": "Always on top (default false)"
                },
                "resizable": {
                    "type": "boolean",
                    "description": "Resizable (default true)"
                },
            },
            "required": ["id", "title", "html"],
        })
    }

    fn declaration(&self) -> Declaration {
        declaration(Risk::Write, false, false, 512)
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: format!(
                "Build window “{}”",
                arguments["title"].as_str().unwrap_or_default()
            ),
            input: arguments["html"].as_str().unwrap_or_default().into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let store = match store() {
                Ok(store) => store,
                Err(error) => return error,
            };
            let id = id_of(&arguments).to_owned();
            let old = store.info(&id).ok();
            let side = |name: &str, fallback: u32| {
                arguments[name]
                    .as_u64()
                    .map(windows::clamp_side)
                    .or_else(|| {
                        old.as_ref()
                            .map(|o| if name == "width" { o.width } else { o.height })
                    })
                    .unwrap_or(fallback)
            };
            let chrome = arguments["chrome"]
                .as_str()
                .and_then(WindowChrome::parse)
                .or_else(|| old.as_ref().map(|o| o.chrome))
                .unwrap_or_default();
            let floating = arguments["floating"]
                .as_bool()
                .or_else(|| old.as_ref().map(|o| o.floating))
                .unwrap_or(false);
            let resizable = arguments["resizable"]
                .as_bool()
                .or_else(|| old.as_ref().map(|o| o.resizable))
                .unwrap_or(true);
            let info = WindowInfo {
                title: windows::clean_title(arguments["title"].as_str().unwrap_or_default()),
                width: side("width", DEFAULT_WIDTH),
                height: side("height", DEFAULT_HEIGHT),
                open: true,
                chrome,
                floating,
                resizable,
            };
            let html = arguments["html"].as_str().unwrap_or_default();
            let saved = store
                .snapshot(&id)
                .and_then(|()| store.save_page(&id, html))
                .and_then(|()| store.save_info(&id, &info));
            if let Err(e) = saved {
                return ToolResult::error("write_failed", e);
            }
            let shown = id.clone();
            // Only a size the model asked for replaces the one the user chose.
            let asked = (arguments["width"].is_u64() || arguments["height"].is_u64())
                .then_some((info.width, info.height));
            app::on_main(move |_| {
                show_with_size(&shown, false, asked);
            });
            ToolResult::ok(format!("Window `{id}` is on screen."))
        })
    }
}

/// Changes one exact part of a page, and shows the result.
pub struct EditWindow;

impl Tool for EditWindow {
    fn name(&self) -> &'static str {
        "edit_window"
    }

    fn description(&self) -> &'static str {
        "Change one part of a window's page: replace the exact text `find`, which must occur \
         exactly once, with `replace`. Call read_window first. Call it several times for \
         several changes. The window reloads, so its scripts start again."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "maxLength": 40, "description": ID},
                "find": {"type": "string", "maxLength": MAX_PAGE},
                "replace": {"type": "string", "maxLength": MAX_PAGE},
            },
            "required": ["id", "find", "replace"],
        })
    }

    fn declaration(&self) -> Declaration {
        declaration(Risk::Write, false, false, 512)
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let find = arguments["find"].as_str().unwrap_or_default();
        let replace = arguments["replace"].as_str().unwrap_or_default();
        Preview {
            title: format!("Edit window {}", id_of(arguments)),
            input: format!("--- find ---\n{find}\n+++ replace +++\n{replace}"),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let store = match store() {
                Ok(store) => store,
                Err(error) => return error,
            };
            let id = id_of(&arguments).to_owned();
            let field = |name: &str| arguments[name].as_str().unwrap_or_default().to_owned();
            let edited = store
                .page(&id)
                .and_then(|page| windows::apply_edit(&page, &field("find"), &field("replace")))
                .and_then(|page| {
                    if page.chars().count() > MAX_PAGE {
                        return Err(format!("the page would pass {MAX_PAGE} characters"));
                    }
                    store.snapshot(&id)?;
                    store.save_page(&id, &page)
                });
            if let Err(e) = edited {
                return ToolResult::error("edit_failed", e);
            }
            let shown = id.clone();
            app::on_main(move |_| show(&shown));
            ToolResult::ok(format!("Window `{id}` updated on screen."))
        })
    }
}

/// Opens or closes a window.
pub struct ShowWindow;

impl Tool for ShowWindow {
    fn name(&self) -> &'static str {
        "show_window"
    }

    fn description(&self) -> &'static str {
        "Open (visible true) or close (visible false) one of the user's windows by name. \
         Closing keeps it: it can be opened again."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "maxLength": 40, "description": ID},
                "visible": {"type": "boolean"},
            },
            "required": ["id", "visible"],
        })
    }

    fn declaration(&self) -> Declaration {
        declaration(Risk::Write, false, false, 256)
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let verb = if arguments["visible"].as_bool() == Some(false) {
            "Close"
        } else {
            "Open"
        };
        Preview {
            title: format!("{verb} window {}", id_of(arguments)),
            input: String::new(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let store = match store() {
                Ok(store) => store,
                Err(error) => return error,
            };
            let id = id_of(&arguments).to_owned();
            if !store.exists(&id) {
                return ToolResult::error("no_window", format!("no window named `{id}`"));
            }
            let visible = arguments["visible"].as_bool().unwrap_or(true);
            let target = id.clone();
            app::on_main(move |_| {
                if visible {
                    show_and_focus(&target);
                } else {
                    hide(&target);
                }
            });
            ToolResult::ok(format!(
                "Window `{id}` {}.",
                if visible { "opened" } else { "closed" }
            ))
        })
    }
}

/// Restores a window to its previous saved version and reloads it.
pub struct RevertWindow;

impl Tool for RevertWindow {
    fn name(&self) -> &'static str {
        "revert_window"
    }

    fn description(&self) -> &'static str {
        "Restore one of the user's windows to its previous saved version (undo the last \
         write_window or edit_window change) and reload it on screen."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"id": {"type": "string", "maxLength": 40, "description": ID}},
            "required": ["id"],
        })
    }

    fn declaration(&self) -> Declaration {
        declaration(Risk::Write, false, false, 256)
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: format!("Revert window {}", id_of(arguments)),
            input: String::new(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let store = match store() {
                Ok(store) => store,
                Err(error) => return error,
            };
            let id = id_of(&arguments).to_owned();
            if let Err(e) = store.revert(&id) {
                return ToolResult::error("revert_failed", e);
            }
            let shown = id.clone();
            app::on_main(move |_| show(&shown));
            ToolResult::ok(format!("Window `{id}` reverted to its previous version."))
        })
    }
}

/// Deletes a window and its data, after the user approves.
pub struct DeleteWindow;

impl Tool for DeleteWindow {
    fn name(&self) -> &'static str {
        "delete_window"
    }

    fn description(&self) -> &'static str {
        "Delete one of the user's windows for good, with its page and saved data."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"id": {"type": "string", "maxLength": 40, "description": ID}},
            "required": ["id"],
        })
    }

    fn declaration(&self) -> Declaration {
        declaration(Risk::Write, true, false, 256)
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: "Delete window".into(),
            input: id_of(arguments).into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let store = match store() {
                Ok(store) => store,
                Err(error) => return error,
            };
            let id = id_of(&arguments).to_owned();
            if let Err(e) = store.delete(&id) {
                return ToolResult::error("delete_failed", e);
            }
            let target = id.clone();
            app::on_main(move |_| quit_host(&target));
            ToolResult::ok(format!("Window `{id}` deleted."))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_chrome_has_macos_traffic_lights() {
        let info = WindowInfo {
            title: "App".into(),
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            open: true,
            chrome: WindowChrome::default(),
            floating: false,
            resizable: true,
        };
        assert_eq!(info.chrome, WindowChrome::Integrated);
        let mask = style_mask(&info);
        assert!(mask.contains(NSWindowStyleMask::Titled));
        assert!(mask.contains(NSWindowStyleMask::Closable));
        assert!(mask.contains(NSWindowStyleMask::Miniaturizable));
        assert!(mask.contains(NSWindowStyleMask::Resizable));
        assert!(mask.contains(NSWindowStyleMask::FullSizeContentView));
    }

    #[test]
    fn reading_and_editing_model_managed_windows_need_no_approval() {
        for decl in [
            ListWindows.declaration(),
            ReadWindow.declaration(),
            WriteWindow.declaration(),
            EditWindow.declaration(),
            RevertWindow.declaration(),
            ShowWindow.declaration(),
        ] {
            assert!(!decl.always_needs_approval);
            assert!(!decl.reads_untrusted);
        }
        assert!(DeleteWindow.declaration().always_needs_approval);
        assert!(ShowWindow.finishes_silently(&json!({"id": "timer", "visible": true})));
        assert!(ShowWindow.finishes_silently(&json!({"id": "timer", "visible": false})));
    }
}
