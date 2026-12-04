//! A word-labelled button that runs a Rust closure.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSButton, NSEvent};
use objc2_foundation::{NSRect, NSString};

pub struct ActionIvars(Box<dyn Fn()>);

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyAction"]
    #[ivars = ActionIvars]
    pub struct Action;

    impl Action {
        #[unsafe(method(run:))]
        fn run(&self, _sender: Option<&AnyObject>) {
            (self.ivars().0)();
        }
    }
);

define_class!(
    // SAFETY: NSButton allows subclassing, and the class has no `Drop`.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyButton"]
    #[ivars = ()]
    struct FirstClickButton;

    impl FirstClickButton {
        // The panel is never key, so the first click must already count.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }
    }
);

/// A button together with its target. AppKit holds targets weakly, so the
/// owner must keep this value alive as long as the button is on screen.
pub struct ActionButton {
    pub view: Retained<NSButton>,
    _action: Retained<Action>,
}

pub fn button(
    mtm: MainThreadMarker,
    title: &str,
    frame: NSRect,
    on_click: impl Fn() + 'static,
) -> ActionButton {
    let action = Action::alloc(mtm).set_ivars(ActionIvars(Box::new(on_click)));
    // SAFETY: `init` is NSObject's designated initializer.
    let action: Retained<Action> = unsafe { msg_send![super(action), init] };

    let this = FirstClickButton::alloc(mtm).set_ivars(());
    // SAFETY: `initWithFrame:` is a designated initializer of NSButton.
    let view: Retained<FirstClickButton> = unsafe { msg_send![super(this), initWithFrame: frame] };
    let view: Retained<NSButton> = Retained::into_super(view);
    view.setTitle(&NSString::from_str(title));
    #[allow(deprecated)]
    view.setBezelStyle(objc2_app_kit::NSBezelStyle::Rounded);
    // SAFETY: `action` implements `run:` and outlives the button (see above).
    unsafe {
        view.setTarget(Some(&action));
        view.setAction(Some(sel!(run:)));
    }
    ActionButton {
        view,
        _action: action,
    }
}
