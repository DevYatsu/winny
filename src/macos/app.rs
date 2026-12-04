//! The macOS composition root: owns the controller and its adapters.
//!
//! Everything here lives on the main thread. Other threads and AppKit
//! callbacks reach it through [`post`], which also prevents re-entrancy.

use std::cell::RefCell;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSTimer;

use super::brain::Brain;
use super::hotkeys::Hotkeys;
use super::listener::Listener;
use super::log::log;
use super::render::MacRenderer;
use crate::adapters::tools::clipboard::{SystemClipboard, TextClipboard};
use crate::core::session::{
    Effect, Input, SessionController, SessionEvent, SessionId, State, UserEvent,
};
use crate::core::view::{Renderer, UiAction, ViewModel};

const DONE_SECONDS: f64 = 1.4;
const ERROR_SECONDS: f64 = 12.0;

pub(super) struct App {
    controller: SessionController,
    renderer: MacRenderer,
    hotkeys: Hotkeys,
    pub(super) listener: Listener,
    brain: Brain,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Queues work on the main thread. Callable from any thread.
pub(super) fn on_main(work: impl FnOnce(&mut App) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        APP.with(|app| {
            if let Some(app) = app.borrow_mut().as_mut() {
                work(app);
            }
        });
    });
}

/// Queues an input for the controller. Callable from any thread.
pub fn post(input: Input) {
    on_main(move |app| app.handle(input));
}

impl App {
    fn handle(&mut self, input: Input) {
        let before = self.controller.state();
        for effect in self.controller.handle(input) {
            self.perform(effect);
        }
        let after = self.controller.state();
        if before != after {
            log!("{before:?} -> {after:?}");
            // Replies are private, so only failures are logged.
            if after == State::Error {
                log!("{}", self.controller.message());
            }
        }
        self.renderer.render(&ViewModel::of(&self.controller));
    }

    fn perform(&mut self, effect: Effect) {
        match effect {
            Effect::RegisterEscape => self.hotkeys.claim_escape(true),
            Effect::UnregisterEscape => self.hotkeys.claim_escape(false),
            Effect::StartDisplayTimer(session, state) => start_display_timer(session, state),
            Effect::StartListening(session) => self.listener.start(session),
            Effect::StopListening => self.listener.stop(),
            Effect::AskModel(session, transcript) => self.brain.ask(session, transcript),
            Effect::Cancel(_) => self.brain.cancel(),
            Effect::ExecuteTool(session, step) => {
                log!("running {}: {}", step.request.tool, step.request.title);
                self.brain.execute(session, step);
            }
            Effect::ContinueModel(session, results) => self.brain.advance(session, results),
        }
    }
}

fn on_ui_action(action: UiAction) {
    match action {
        UiAction::Copy(text) => {
            if let Err(e) = SystemClipboard.write(&text) {
                log!("could not copy: {e}");
            }
        }
        UiAction::Close => post(Input::User(UserEvent::Close)),
    }
}

fn start_display_timer(session: SessionId, state: State) {
    let seconds = match state {
        State::Done => DONE_SECONDS,
        State::Error => ERROR_SECONDS,
        // An answer stays until the user closes it.
        _ => return,
    };
    let fire = RcBlock::new(move |_| {
        post(Input::Session(session, SessionEvent::DisplayTimerElapsed));
    });
    // SAFETY: the block is `'static` and runs on the main run loop.
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(seconds, false, &fire) };
}

/// Runs winny as an accessory app until the process is terminated.
pub fn run() {
    let mtm = MainThreadMarker::new().expect("run() must be called on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    // `LSUIElement` covers the bundled app. This call also covers `cargo run`.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let brain = match Brain::new() {
        Ok(brain) => brain,
        Err(e) => return log!("cannot start the async runtime: {e}"),
    };
    APP.with(|slot| {
        *slot.borrow_mut() = Some(App {
            controller: SessionController::new(),
            renderer: MacRenderer::new(mtm, on_ui_action),
            hotkeys: Hotkeys::new(Hotkeys::default_activation()),
            listener: Listener::default(),
            brain,
        });
    });
    log!("ready");
    app.run();
}
