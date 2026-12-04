//! The macOS composition root: owns the controller and its adapters.
//!
//! Everything here lives on the main thread. Other threads and AppKit
//! callbacks reach it through [`post`], which also prevents re-entrancy.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSTimer;

use super::audio;
use super::brain::Brain;
use super::hotkeys::Hotkeys;
use super::keychain::Keychain;
use super::listener::Listener;
use super::log::log;
use super::render::MacRenderer;
use super::settings_window::{self, Purpose};
use super::sound;
use super::speech;
use crate::adapters::config_file::{self, Settings};
use crate::adapters::tools::clipboard::{SystemClipboard, TextClipboard};
use crate::core::session::{
    Effect, Input, SessionController, SessionEvent, SessionId, State, StepId, UserEvent,
};
use crate::core::view::{Renderer, UiAction, ViewModel};

const DONE_SECONDS: f64 = 1.4;
const ERROR_SECONDS: f64 = 12.0;
/// How long a card must be on screen before Accept counts.
const READING_TIME: Duration = Duration::from_millis(600);
/// Longer for Return, which the user may be pressing in another app.
const KEY_READING_TIME: Duration = Duration::from_millis(1500);

pub(super) struct App {
    controller: SessionController,
    renderer: MacRenderer,
    hotkeys: Hotkeys,
    pub(super) listener: Listener,
    brain: Brain,
    /// When the pending request went to the model, until its first response.
    asked: Option<Instant>,
    /// The step whose approval card is on screen, and since when.
    card: Option<(StepId, Instant)>,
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
        if matches!(
            input,
            Input::Session(
                _,
                SessionEvent::ModelText(_)
                    | SessionEvent::ModelReply(_)
                    | SessionEvent::ModelAnswer(_)
                    | SessionEvent::ModelDone
                    | SessionEvent::ModelToolRequests(_)
            )
        ) && let Some(asked) = self.asked.take()
        {
            log!("first response after {} ms", asked.elapsed().as_millis());
        }
        let before = self.controller.state();
        for effect in self.controller.handle(input) {
            self.perform(effect);
        }
        let after = self.controller.state();
        if before != after {
            log!("{before:?} -> {after:?}");
            // The music winny paused for the conversation plays again.
            if after == State::Idle {
                audio::resume_players();
            }
            // Replies are private, so only failures are logged.
            if after == State::Error {
                log!("{}", self.controller.message());
            }
        }
        let waiting = (after == State::AwaitingApproval)
            .then(|| self.controller.current_step().map(|step| step.id))
            .flatten();
        if waiting != self.card.map(|(id, _)| id) {
            self.card = waiting.map(|id| (id, Instant::now()));
        }
        self.hotkeys.claim_return(waiting.is_some());
        self.renderer.render(&ViewModel::of(&self.controller));
    }

    /// Accepts the card on screen, once it has been there long enough to be
    /// read: the second press of a double press, or a click meant for the
    /// card before, lands on the next card.
    pub(super) fn accept_card(&mut self, by_keyboard: bool) {
        // Return may be typed for another app just as a card appears.
        let wait = if by_keyboard {
            KEY_READING_TIME
        } else {
            READING_TIME
        };
        if let Some((id, since)) = self.card
            && since.elapsed() >= wait
        {
            self.handle(Input::User(UserEvent::Accept(id)));
        }
    }

    fn start_listening(&mut self, session: SessionId) {
        // winny must not hear itself reading, nor the music.
        speech::stop();
        audio::pause_players();
        // Reading the config here surfaces mistakes before the user speaks.
        match settings() {
            Ok(settings) => {
                self.listener.language = settings.config.language;
                self.listener.start(session);
            }
            Err(message) => post(Input::Session(session, SessionEvent::Failed(message))),
        }
    }

    fn perform(&mut self, effect: Effect) {
        match effect {
            Effect::RegisterEscape => self.hotkeys.claim_escape(true),
            Effect::UnregisterEscape => {
                speech::stop();
                self.hotkeys.claim_escape(false);
            }
            Effect::StartDisplayTimer(session, state) => start_display_timer(session, state),
            Effect::StartListening(session) => self.start_listening(session),
            Effect::StopListening => self.listener.stop(),
            Effect::PlayChime(chime) => sound::play(chime),
            Effect::DismissAfter(session, seconds) => dismiss_after(session, f64::from(seconds)),
            Effect::OpenSettings => settings_window::open(Purpose::Settings),
            Effect::AskModel(session, transcript) => {
                self.asked = Some(Instant::now());
                self.brain.ask(session, transcript);
            }
            Effect::FollowUp(session, transcript) => {
                self.asked = Some(Instant::now());
                self.brain.follow_up(session, transcript);
            }
            Effect::Cancel(_) => self.brain.cancel(),
            Effect::ExecuteTool(session, step) => {
                log!("running {}: {}", step.request.tool, step.request.title);
                self.brain.execute(session, step);
            }
            Effect::ContinueModel(session, results) => self.brain.advance(session, results),
        }
    }
}

fn settings() -> Result<Settings, String> {
    let settings = config_file::load(&Keychain)?;
    for warning in &settings.warnings {
        log!("{warning}");
    }
    Ok(settings)
}

fn on_ui_action(action: UiAction) {
    match action {
        UiAction::Copy(text) => {
            if let Err(e) = SystemClipboard.write(&text) {
                log!("could not copy: {e}");
            }
        }
        // The view model only offers addresses the reply shows.
        UiAction::Open(url) => {
            if let Err(e) = open::that_detached(&url) {
                log!("could not open the link: {e}");
            }
        }
        UiAction::Say(words) => post(Input::User(UserEvent::Say(words))),
        UiAction::Speak(text) => {
            // The microphone closes first, or winny would hear itself.
            post(Input::User(UserEvent::Mute));
            on_main(move |_| speech::read(&text));
        }
        UiAction::Reject(step) => post(Input::User(UserEvent::Reject(step))),
        UiAction::Accept(step) => on_main(move |app| {
            if app.card.is_some_and(|(id, _)| id == step) {
                app.accept_card(false);
            }
        }),
    }
}

fn start_display_timer(session: SessionId, state: State) {
    match state {
        State::Done => dismiss_after(session, DONE_SECONDS),
        State::Error => dismiss_after(session, ERROR_SECONDS),
        // An answer stays until the user closes it.
        _ => {}
    }
}

fn dismiss_after(session: SessionId, seconds: f64) {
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
    let (hotkey, needs_setup) = match settings() {
        Ok(settings) => (settings.hotkey, settings.config.needs_key()),
        Err(message) => {
            log!("{message} Using option+a until it is fixed.");
            (HotKey::new(Some(Modifiers::ALT), Code::KeyA), true)
        }
    };
    APP.with(|slot| {
        *slot.borrow_mut() = Some(App {
            controller: SessionController::new(),
            renderer: MacRenderer::new(mtm, on_ui_action),
            hotkeys: Hotkeys::new(hotkey),
            listener: Listener::default(),
            brain,
            asked: None,
            card: None,
        });
    });
    // Queued, so the windows open once the run loop is running.
    on_main(|_| super::custom_window::restore());
    if needs_setup {
        // Queued, so the window opens once the run loop is running.
        on_main(|_| settings_window::open(Purpose::Welcome));
    }
    log!("ready");
    app.run();
}
