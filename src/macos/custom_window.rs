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
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowDelegate, NSWindowStyleMask};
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
use crate::core::windows::{self, MAX_PAGE, WindowInfo};

/// The name pages post their data to.
const BRIDGE: &str = "winny";
const DEFAULT_WIDTH: u32 = 420;
const DEFAULT_HEIGHT: u32 = 520;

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
            // SAFETY: reading the body of a live message.
            let body = unsafe { message.body() };
            let Some(text) = body.downcast_ref::<NSString>().map(|s| s.to_string()) else {
                return;
            };
            let id = &self.ivars().id;
            if let Err(e) = WindowStore::user().and_then(|store| store.save_data(id, &text)) {
                log!("window {id}: could not keep its data: {e}");
            }
        }
    }
);

struct Page {
    window: Retained<NSWindow>,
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
            page.web
                .configuration()
                .userContentController()
                .removeScriptMessageHandlerForName(&NSString::from_str(BRIDGE));
        }
    }
}

/// Shows the window with its latest page, opening it if needed. The app is not
/// activated, so the conversation keeps the user's attention and keyboard.
pub fn show(id: &str) {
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
    PAGES.with(|pages| {
        let mut pages = pages.borrow_mut();
        let entry = pages
            .entry(id.to_owned())
            .or_insert_with(|| open_page(mtm, id, &info));
        entry.window.setTitle(&NSString::from_str(&info.title));
        load(&entry.web, &page, data.as_deref());
        entry.window.orderFrontRegardless();
    });
    let _ = store.set_open(id, true);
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

fn open_page(mtm: MainThreadMarker, id: &str, info: &WindowInfo) -> Page {
    let frame = rect(0.0, 0.0, f64::from(info.width), f64::from(info.height));
    // SAFETY: a plain window initializer.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: `Retained` owns the window, so AppKit must not release it.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitlebarAppearsTransparent(true);
    window.center();
    // AppKit remembers where the user put it, across launches.
    window.setFrameAutosaveName(&NSString::from_str(&format!("winny.window.{id}")));

    let delegate = PageDelegate::alloc(mtm).set_ivars(PageIvars { id: id.to_owned() });
    // SAFETY: `init` is NSObject's designated initializer.
    let delegate: Retained<PageDelegate> = unsafe { msg_send![super(delegate), init] };
    // SAFETY: standard WebKit configuration; the handler outlives the page.
    let web = unsafe {
        let configuration = WKWebViewConfiguration::new(mtm);
        configuration
            .userContentController()
            .addScriptMessageHandler_name(
                ProtocolObject::from_ref(&*delegate),
                &NSString::from_str(BRIDGE),
            );
        let web =
            WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &configuration);
        web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        web
    };
    window.setContentView(Some(&web));
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // Pages with text fields need copy and paste.
    settings_window::install_edit_menu(mtm);
    Page {
        window,
        web,
        _delegate: delegate,
    }
}

fn load(web: &WKWebView, page: &str, data: Option<&str>) {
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
        web.loadHTMLString_baseURL(&NSString::from_str(&windows::document(page)), None);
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
                .map(|(id, info)| json!({"id": id, "title": info.title, "open": info.open}))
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
            let info = WindowInfo {
                title: windows::clean_title(arguments["title"].as_str().unwrap_or_default()),
                width: side("width", DEFAULT_WIDTH),
                height: side("height", DEFAULT_HEIGHT),
                open: true,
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
