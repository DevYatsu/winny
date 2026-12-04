//! A floating panel that accepts clicks without taking keyboard focus.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSColor, NSPanel,
    NSScreen, NSStatusWindowLevel, NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

const FADE_SECONDS: f64 = 0.14;
/// How far below the top of the screen a panel's top edge first appears.
const TOP_SHARE: f64 = 0.22;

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
        // The system animation is off; `show` fades in unless motion is reduced.
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        Self { panel }
    }

    /// Replaces the content and shows the panel in the upper part of the
    /// active screen, centred across it.
    pub fn show(&self, content: &NSView) {
        let size = content.frame().size;
        if let Some(screen) = NSScreen::mainScreen(self.panel.mtm()) {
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
            let origin = NSPoint::new(area.origin.x + (area.size.width - size.width) / 2.0, y);
            self.panel
                .setFrame_display(NSRect::new(origin, size), false);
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
