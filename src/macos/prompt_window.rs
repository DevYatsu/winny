//! Compact keyboard text-input prompt so users can type to winny whenever
//! voice is inconvenient or dictation is unavailable.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSColor, NSControlSize, NSFont, NSStatusWindowLevel,
    NSTextField, NSTextFieldBezelStyle, NSView, NSWindow, NSWindowCollectionBehavior,
    NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSString, ns_string};

use super::app;
use super::button::{ActionButton, button};
use super::glass;
use super::render::rect;
use super::settings_window;
use crate::core::session::{Input, UserEvent};

const WIDTH: f64 = 440.0;
const HEIGHT: f64 = 52.0;
const PADDING: f64 = 12.0;
const FIELD_HEIGHT: f64 = 28.0;
const SEND_WIDTH: f64 = 64.0;
const RADIUS: f64 = 16.0;

define_class!(
    // SAFETY: NSWindow allows subclassing and has no `Drop`.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyPromptWindow"]
    #[ivars = ()]
    struct PromptWindow;

    impl PromptWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            true
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            close();
        }
    }
);

define_class!(
    // SAFETY: NSObject has no subclassing requirements and no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyPromptDelegate"]
    #[ivars = ()]
    struct PromptDelegate;

    unsafe impl NSObjectProtocol for PromptDelegate {}

    unsafe impl NSWindowDelegate for PromptDelegate {
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: &NSNotification) {
            close();
        }
    }

    impl PromptDelegate {
        #[unsafe(method(submitField:))]
        fn submit_field(&self, _sender: &AnyObject) {
            submit();
        }
    }
);

struct Prompt {
    window: Retained<PromptWindow>,
    field: Retained<NSTextField>,
    _send: ActionButton,
    _delegate: Retained<PromptDelegate>,
}

thread_local! {
    static OPEN: RefCell<Option<Prompt>> = const { RefCell::new(None) };
}

/// Opens the floating keyboard prompt bar and focuses its input field.
pub fn open(placeholder: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    close();
    let frame = rect(0.0, 0.0, WIDTH, HEIGHT);
    let this = PromptWindow::alloc(mtm).set_ivars(());
    // SAFETY: designated initializer of NSWindow.
    let window: Retained<PromptWindow> = unsafe {
        msg_send![
            super(this),
            initWithContentRect: frame,
            styleMask: NSWindowStyleMask::Borderless,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    // SAFETY: `Retained` owns the window.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setLevel(NSStatusWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(true);
    window.setMovableByWindowBackground(true);

    let delegate = PromptDelegate::alloc(mtm).set_ivars(());
    // SAFETY: `init` is NSObject's designated initializer.
    let delegate: Retained<PromptDelegate> = unsafe { msg_send![super(delegate), init] };
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

    let field = NSTextField::textFieldWithString(ns_string!(""), mtm);
    field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
    field.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
    field.setFont(Some(&NSFont::systemFontOfSize(14.0)));
    field.setFrame(rect(
        PADDING,
        (HEIGHT - FIELD_HEIGHT) / 2.0,
        WIDTH - 2.0 * PADDING - SEND_WIDTH - 8.0,
        FIELD_HEIGHT,
    ));
    // Pressing Return inside the field submits immediately.
    // SAFETY: `PromptDelegate` is kept alive by `Prompt`.
    unsafe {
        field.setTarget(Some(&delegate));
        field.setAction(Some(sel!(submitField:)));
    }

    let send = button(
        mtm,
        "Ask",
        rect(
            WIDTH - PADDING - SEND_WIDTH,
            (HEIGHT - FIELD_HEIGHT) / 2.0,
            SEND_WIDTH,
            FIELD_HEIGHT,
        ),
        submit,
    );
    send.view.setControlSize(NSControlSize::Regular);
    send.view.setBezelColor(Some(&NSColor::systemBlueColor()));

    let inner = NSView::initWithFrame(NSView::alloc(mtm), frame);
    inner.addSubview(&field);
    inner.addSubview(&send.view);
    let content = glass::background(mtm, &inner, RADIUS);
    window.setContentView(Some(&content));
    window.center();

    settings_window::install_edit_menu(mtm);
    let application = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    application.activateIgnoringOtherApps(true);
    window.makeKeyAndOrderFront(None);
    window.makeFirstResponder(Some(&field));

    OPEN.with(|slot| {
        *slot.borrow_mut() = Some(Prompt {
            window,
            field,
            _send: send,
            _delegate: delegate,
        });
    });
}

pub fn close() {
    let old = OPEN.with(|slot| slot.borrow_mut().take());
    if let Some(prompt) = old {
        prompt.window.close();
    }
}

fn submit() {
    let text = OPEN.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|prompt| prompt.field.stringValue().to_string())
    });
    close();
    if let Some(text) = text
        && !text.trim().is_empty()
    {
        app::post(Input::User(UserEvent::SubmitText(text)));
    }
}
