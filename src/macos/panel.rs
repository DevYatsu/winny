//! A floating panel that accepts clicks and drags without taking keyboard focus.

use std::cell::Cell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSColor, NSPanel,
    NSScreen, NSStatusWindowLevel, NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowDelegate, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSNotification, NSPoint, NSRect, NSSize};

const FADE_SECONDS: f64 = 0.14;
/// How far below the top of the screen a panel's top edge first appears.
const TOP_SHARE: f64 = 0.22;

/// Shared `(center_x, top_y)` screen point remembered after the user drags
/// either the HUD or the message sheet, so both stay where they were placed.
#[derive(Clone, Default)]
pub struct Anchor(Rc<Cell<Option<NSPoint>>>);

impl Anchor {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self) -> Option<NSPoint> {
        self.0.get()
    }

    fn set(&self, point: NSPoint) {
        self.0.set(Some(point));
    }

    pub fn clear(&self) {
        self.0.set(None);
    }

    pub fn is_set(&self) -> bool {
        self.0.get().is_some()
    }
}

struct DelegateIvars {
    anchor: Anchor,
    repositioning: Rc<Cell<bool>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyPanelDelegate"]
    #[ivars = DelegateIvars]
    struct PanelDelegate;

    unsafe impl NSObjectProtocol for PanelDelegate {}

    unsafe impl NSWindowDelegate for PanelDelegate {
        #[unsafe(method(windowDidMove:))]
        fn window_did_move(&self, notification: &NSNotification) {
            if self.ivars().repositioning.get() {
                return;
            }
            let Some(object) = notification.object() else {
                return;
            };
            let Ok(window) = object.downcast::<Panel>() else {
                return;
            };
            let frame = window.frame();
            self.ivars().anchor.set(NSPoint::new(
                frame.origin.x + frame.size.width / 2.0,
                frame.origin.y + frame.size.height,
            ));
        }
    }
);

define_class!(
    // SAFETY: NSPanel allows subclassing, and the class has no `Drop`.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "WinnyPanel"]
    #[ivars = ()]
    struct Panel;

    impl Panel {
        // Refusing key status keeps keystrokes and the selection in the
        // user's app, even after a click on one of our buttons.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            false
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            false
        }
    }
);

pub struct FloatingPanel {
    panel: Retained<Panel>,
    anchor: Anchor,
    repositioning: Rc<Cell<bool>>,
    /// Kept alive because `NSWindow` holds its delegate weakly.
    _delegate: Retained<PanelDelegate>,
}

impl FloatingPanel {
    pub fn new(mtm: MainThreadMarker, anchor: Anchor) -> Self {
        let this = Panel::alloc(mtm).set_ivars(());
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: this is the designated initializer of NSPanel.
        let panel: Retained<Panel> = unsafe {
            msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        // SAFETY: `Retained` owns the window, so AppKit must not release it.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setHidesOnDeactivate(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setMovable(true);
        panel.setMovableByWindowBackground(true);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        // The system animation is off; `show` fades in unless motion is reduced.
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);

        let repositioning = Rc::new(Cell::new(false));
        let delegate = PanelDelegate::alloc(mtm).set_ivars(DelegateIvars {
            anchor: anchor.clone(),
            repositioning: repositioning.clone(),
        });
        // SAFETY: `init` is NSObject's designated initializer.
        let delegate: Retained<PanelDelegate> = unsafe { msg_send![super(delegate), init] };
        panel.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

        Self {
            panel,
            anchor,
            repositioning,
            _delegate: delegate,
        }
    }

    /// Replaces the content and shows the panel at the user's dragged position,
    /// or in the upper part of the active screen if it has not been moved.
    pub fn show(&self, content: &NSView) {
        let size = content.frame().size;
        let mtm = self.panel.mtm();
        let origin = if let Some(anchor) = self.anchor.get() {
            screen_containing(mtm, anchor)
                .or_else(|| NSScreen::mainScreen(mtm))
                .map(|screen| {
                    let area = screen.visibleFrame();
                    let max_x = (area.origin.x + area.size.width - size.width).max(area.origin.x);
                    let max_y = (area.origin.y + area.size.height - size.height).max(area.origin.y);
                    let x = (anchor.x - size.width / 2.0).clamp(area.origin.x, max_x);
                    let y = (anchor.y - size.height).clamp(area.origin.y, max_y);
                    NSPoint::new(x, y)
                })
        } else {
            NSScreen::mainScreen(mtm).map(|screen| {
                let area = screen.visibleFrame();
                // The top edge sits a fixed share below the screen's top, as
                // Spotlight's does, so the panel can grow downward as text arrives.
                let top = area.origin.y + area.size.height * (1.0 - TOP_SHARE);
                let first = (top - size.height).max(area.origin.y);
                // A panel already on screen keeps its top edge and grows down, so
                // text being written does not jump; it only rises to stay on screen.
                let y = if self.panel.isVisible() {
                    let frame = self.panel.frame();
                    (frame.origin.y + frame.size.height - size.height).max(area.origin.y)
                } else {
                    first
                };
                NSPoint::new(area.origin.x + (area.size.width - size.width) / 2.0, y)
            })
        };
        if let Some(origin) = origin {
            self.repositioning.set(true);
            self.panel
                .setFrame_display(NSRect::new(origin, size), false);
            self.repositioning.set(false);
        }
        self.panel.setContentView(Some(content));
        let appearing = !self.panel.isVisible()
            && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        if appearing {
            self.panel.setAlphaValue(0.0);
        }
        // `makeKeyAndOrderFront` would steal focus; this call does not.
        self.panel.orderFrontRegardless();
        if appearing {
            NSAnimationContext::beginGrouping();
            NSAnimationContext::currentContext().setDuration(FADE_SECONDS);
            self.panel.animator().setAlphaValue(1.0);
            NSAnimationContext::endGrouping();
        }
    }

    pub fn hide(&self) {
        self.panel.orderOut(None);
        // Dropping the content stops its animations and frees its layers.
        self.panel.setContentView(None);
    }

    pub fn is_visible(&self) -> bool {
        self.panel.isVisible()
    }

    pub fn is_key(&self) -> bool {
        self.panel.isKeyWindow()
    }
}

fn screen_containing(mtm: MainThreadMarker, point: NSPoint) -> Option<Retained<NSScreen>> {
    NSScreen::screens(mtm).into_iter().find(|screen| {
        let f = screen.frame();
        point.x >= f.origin.x
            && point.x <= f.origin.x + f.size.width
            && point.y >= f.origin.y
            && point.y <= f.origin.y + f.size.height
    })
}
