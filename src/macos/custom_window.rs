//! The user's own windows: pages the model writes, shown in a web view.
//!
//! A page can reach nothing outside itself. Its policy blocks every load, the
//! navigation delegate refuses to leave the page, and there is no UI delegate,
//! so `window.open` does nothing. Its only way out is `winny.save`, which
//! stores JSON in the window's own folder.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor,
    NSFloatingWindowLevel, NSNormalWindowLevel, NSWindow, NSWindowDelegate, NSWindowStyleMask,
    NSWindowTitleVisibility,
};
use objc2_foundation::{NSNotification, NSSize, NSString};
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKScriptMessage,
    WKScriptMessageHandler, WKUserContentController, WKUserScript, WKUserScriptInjectionTime,
    WKWebView, WKWebViewConfiguration,
};
use serde_json::{Value, json};

use super::app;
use super::log::log;
use super::render::rect;
use super::settings_window;
use crate::adapters::window_store::WindowStore;
use crate::core::llm::BoxFuture;
use crate::core::tool::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::core::windows::{self, MAX_PAGE, WindowChrome, WindowInfo};

/// The name pages post their data to.
const BRIDGE: &str = "winny";
/// The name borderless pages post to when their hover close pill is clicked.
const CLOSE_BRIDGE: &str = "winnyClose";
const DEFAULT_WIDTH: u32 = 420;
const DEFAULT_HEIGHT: u32 = 520;
const BORDERLESS_RADIUS: f64 = 14.0;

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
                DispatchQueue::main().exec_async(move || hide(&id));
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

struct Page {
    window: Retained<CustomWindow>,
    web: Retained<WKWebView>,
    /// Held here: the window and the web view keep their delegates weakly.
    _delegate: Retained<PageDelegate>,
}

thread_local! {
    static PAGES: RefCell<HashMap<String, Page>> = RefCell::new(HashMap::new());
}

fn forget(id: &str) {
    if let Some(page) = PAGES.with(|pages| pages.borrow_mut().remove(id)) {
        // The content controller holds the handler strongly: let it go.
        // SAFETY: removing a handler this module added.
        unsafe {
            let controller = page.web.configuration().userContentController();
            controller.removeScriptMessageHandlerForName(&NSString::from_str(BRIDGE));
            controller.removeScriptMessageHandlerForName(&NSString::from_str(CLOSE_BRIDGE));
        }
    }
    if let Some(mtm) = MainThreadMarker::new() {
        sync_dock_policy(mtm);
    }
}

/// Shows winny in the macOS Dock and Cmd+Tab while at least one created app is
/// open, and returns it to an accessory app once the last one closes.
fn sync_dock_policy(mtm: MainThreadMarker) {
    let has_open = PAGES.with(|pages| !pages.borrow().is_empty());
    let desired = if has_open {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    let application = NSApplication::sharedApplication(mtm);
    if application.activationPolicy() != desired {
        application.setActivationPolicy(desired);
    }
}

/// Shows the window with its latest page, opening it if needed. The app is not
/// activated, so the conversation keeps the user's attention and keyboard.
pub fn show(id: &str) {
    show_inner(id, false);
}

/// Opens (or brings forward) the window and activates winny so the user can
/// interact with it immediately from the menu bar.
pub fn show_and_focus(id: &str) {
    show_inner(id, true);
}

/// Whether the window is currently open on screen.
pub fn is_open(id: &str) -> bool {
    PAGES.with(|pages| pages.borrow().contains_key(id))
}

fn show_inner(id: &str, focus: bool) {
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
    sync_dock_policy(mtm);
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

/// Deletes a window from disk and closes it if open.
pub fn delete_now(id: &str) -> Result<(), String> {
    let store = WindowStore::user()?;
    store.delete(id)?;
    hide(id);
    Ok(())
}

/// Clears a window's saved JSON data and reloads it if currently open.
pub fn reset_data(id: &str) -> Result<(), String> {
    let store = WindowStore::user()?;
    store.clear_data(id)?;
    if is_open(id) {
        show(id);
    }
    Ok(())
}

/// Resizes the window's content, when the model asked for a size.
pub fn resize(id: &str, width: u32, height: u32) {
    PAGES.with(|pages| {
        if let Some(page) = pages.borrow().get(id) {
            page.window
                .setContentSize(NSSize::new(f64::from(width), f64::from(height)));
        }
    });
}

/// Closes the window if it is open.
pub fn hide(id: &str) {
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
        // A page written in an earlier session may carry injected text.
        declaration(Risk::Read, false, true, MAX_PAGE * 4 + 1024)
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
        "Build an app, tool or widget the user asks for as a window of its own, or replace \
         its whole page, and show it at once. This is how winny makes apps: a real web app \
         in one HTML page that looks like a native Mac app, with working JavaScript, never \
         a placeholder. \
         Choose the window design deliberately with `chrome`, `floating` and `resizable`: \
         use `integrated` (default) for most apps so the page fills the whole window behind \
         transparent traffic lights—pad top content with `var(--winny-top-inset)` (28px in \
         integrated mode, 0px otherwise) so controls never collide with the traffic lights; \
         use `borderless` with `floating: true` for compact widgets like timers, stopwatches \
         or clocks so there is no title bar at all; use `standard` only for classic utility \
         windows that want a separate title bar. Every window is draggable by its background. \
         The window stays across launches. Write a complete, polished HTML page with inline \
         CSS and JavaScript. It has no network: use no external scripts, fonts or images; draw \
         with CSS or inline SVG. Use font-family: -apple-system, system-ui; generous spacing; \
         and support light and dark mode with prefers-color-scheme. To keep data across \
         launches (a checklist, notes, settings), read window.winny.data (null at first) and \
         call window.winny.save(value) with any JSON value whenever it changes. Links and \
         forms cannot leave the page. Keep the page compact: it is written in one reply. For \
         a small change, prefer edit_window."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "maxLength": 40, "description": ID},
                "title": {"type": "string", "maxLength": 60},
                "html": {"type": "string", "maxLength": MAX_PAGE},
                "width": {"type": "integer", "description": "Content width in points, 200 to 1600"},
                "height": {"type": "integer", "description": "Content height in points, 200 to 1600"},
                "chrome": {
                    "type": "string",
                    "enum": ["integrated", "borderless", "standard"],
                    "description": "Window frame style: integrated (default, full-size content behind traffic lights), borderless (no title bar, ideal for widgets like timers), or standard (classic title bar)."
                },
                "floating": {
                    "type": "boolean",
                    "description": "Keep the window above other windows (true for timers or widgets; default false)."
                },
                "resizable": {
                    "type": "boolean",
                    "description": "Allow resizing the window (default true; false for fixed-size compact widgets)."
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
                .save_page(&id, html)
                .and_then(|()| store.save_info(&id, &info));
            if let Err(e) = saved {
                return ToolResult::error("write_failed", e);
            }
            let shown = id.clone();
            // Only a size the model asked for replaces the one the user chose.
            let asked = arguments["width"].is_u64() || arguments["height"].is_u64();
            let (width, height) = (info.width, info.height);
            app::on_main(move |_| {
                show(&shown);
                if asked {
                    resize(&shown, width, height);
                }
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
        Preview {
            title: format!("Edit window {}", id_of(arguments)),
            input: arguments["replace"].as_str().unwrap_or_default().into(),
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
                    show(&target);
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
            app::on_main(move |_| hide(&target));
            ToolResult::ok(format!("Window `{id}` deleted."))
        })
    }
}
