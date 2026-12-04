//! A floating panel that accepts clicks without taking keyboard focus.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSScreen, NSStatusWindowLevel, NSView,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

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

/// Margin between the panel and the edges of the visible screen area.
const MARGIN: f64 = 16.0;

pub struct FloatingPanel {
    panel: Retained<Panel>,
}

impl FloatingPanel {
    pub fn new(mtm: MainThreadMarker) -> Self {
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
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        // No appearance animation, which also respects Reduce Motion.
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        Self { panel }
    }

    /// Replaces the content and places the panel in the top-right corner of
    /// the active screen, `top` points below the menu bar.
    pub fn show(&self, content: &NSView, top: f64) {
        let size = content.frame().size;
        let mtm = self.panel.mtm();
        if let Some(screen) = NSScreen::mainScreen(mtm) {
            let area = screen.visibleFrame();
            let origin = NSPoint::new(
                area.origin.x + area.size.width - size.width - MARGIN,
                area.origin.y + area.size.height - size.height - MARGIN - top,
            );
            self.panel
                .setFrame_display(NSRect::new(origin, size), false);
        }
        self.panel.setContentView(Some(content));
        // `makeKeyAndOrderFront` would steal focus; this call does not.
        self.panel.orderFrontRegardless();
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
