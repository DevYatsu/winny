//! Spike for issue #2: a window that never takes keyboard focus.
//!
//! Run `cargo run --example spike_focus`, then type in another app.
//! The panel shows and hides every 4 s. Option+A toggles it too.
//! Quit with Ctrl+C.

#[cfg(target_os = "macos")]
fn main() {
    spike::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod spike {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use block2::RcBlock;
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSView, NSWorkspace};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSTimer};
    use winny::macos::button::{ActionButton, button};
    use winny::macos::glass;
    use winny::macos::panel::FloatingPanel;

    struct Spike {
        panel: FloatingPanel,
        content: Retained<NSView>,
        _button: ActionButton,
    }

    impl Spike {
        fn toggle(&self, why: &str) {
            if self.panel.is_visible() {
                self.panel.hide();
            } else {
                self.panel.show(&self.content);
            }
            report(why, &self.panel);
        }
    }

    fn report(why: &str, panel: &FloatingPanel) {
        let front = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .and_then(|app| app.localizedName())
            .map(|name| name.to_string())
            .unwrap_or_default();
        println!(
            "{why}: visible={} panel_is_key={} frontmost={front:?}",
            panel.is_visible(),
            panel.is_key()
        );
    }

    fn frame(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

        let state: Rc<RefCell<Option<Rc<Spike>>>> = Rc::default();
        let clicks = Rc::new(Cell::new(0u32));
        let on_click = {
            let state = state.clone();
            move || {
                clicks.set(clicks.get() + 1);
                if let Some(spike) = state.borrow().as_ref() {
                    report(&format!("click #{}", clicks.get()), &spike.panel);
                }
            }
        };
        let test = button(mtm, "Test", frame(20.0, 20.0, 120.0, 32.0), on_click);
        let inner = NSView::initWithFrame(NSView::alloc(mtm), frame(0.0, 0.0, 160.0, 72.0));
        inner.addSubview(&test.view);
        let spike = Rc::new(Spike {
            panel: FloatingPanel::new(mtm, winny::macos::panel::Anchor::new()),
            content: glass::background(mtm, &inner, 18.0),
            _button: test,
        });
        *state.borrow_mut() = Some(spike.clone());

        let manager = GlobalHotKeyManager::new().expect("hotkey manager");
        manager
            .register(HotKey::new(Some(Modifiers::ALT), Code::KeyA))
            .expect("register Option+A");
        GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                println!("hotkey received");
                dispatch2::DispatchQueue::main().exec_async(|| HOTKEY.with(|h| h.run()));
            }
        }));
        HOTKEY.with(|h| {
            let spike = spike.clone();
            h.set(Box::new(move || spike.toggle("hotkey")));
        });

        let tick = RcBlock::new(move |_| spike.toggle("timer"));
        // SAFETY: the block runs on this thread's run loop, which is the main one.
        let _timer =
            unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(4.0, true, &tick) };

        app.run();
    }

    #[derive(Default)]
    struct Callback(RefCell<Option<Box<dyn Fn()>>>);

    impl Callback {
        fn set(&self, f: Box<dyn Fn()>) {
            *self.0.borrow_mut() = Some(f);
        }
        fn run(&self) {
            if let Some(f) = self.0.borrow().as_ref() {
                f();
            }
        }
    }

    thread_local! {
        static HOTKEY: Callback = Callback::default();
    }
}
