//! The macOS composition root: owns the controller and its adapters.
//!
//! Everything here lives on the main thread. Other threads and AppKit
//! callbacks reach it through [`post`], which also prevents re-entrancy.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSTimer;

use crate::config::file::{self as config_file, Settings};
use crate::config::keychain::Keychain;
use crate::listen::{audio, listener::Listener, sound};
use crate::llm::brain::Brain;
use crate::log::log;
use crate::session::hotkeys::Hotkeys;
use crate::session::{
    Effect, Input, Reply, SessionController, SessionEvent, SessionId, State, StepId, UserEvent,
};
use crate::stats;
use crate::tools::clipboard::{SystemClipboard, TextClipboard};
use crate::ui::prompt_window;
use crate::ui::render::MacRenderer;
use crate::ui::settings_window::{self, Purpose};
use crate::ui::speech;
use crate::ui::stats_window;
use crate::ui::status_bar::StatusBar;
use crate::ui::view::{AcceptState, Renderer, UiAction, ViewModel};

const DONE_SECONDS: f64 = 1.4;
const ERROR_SECONDS: f64 = 12.0;
const HISTORY_LIMIT: usize = 5;
/// How long a card must be on screen before Accept counts.
const READING_TIME: Duration = Duration::from_millis(600);
/// Longer for Return, which the user may be pressing in another app.
const KEY_READING_TIME: Duration = Duration::from_millis(1500);

pub(crate) struct App {
    controller: SessionController,
    renderer: MacRenderer,
    hotkeys: Hotkeys,
    hotkey_label: String,
    _status_bar: StatusBar,
    pub(crate) listener: Listener,
    brain: Brain,
    /// When the pending request went to the model, until its first response.
    asked: Option<Instant>,
    /// The step whose approval card is on screen, and since when.
    card: Option<(StepId, Instant)>,
    /// Recent non-empty replies so accidentally dismissed answers can be reopened.
    history: VecDeque<Reply>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Queues work on the main thread. Callable from any thread.
pub(crate) fn on_main(work: impl FnOnce(&mut App) + Send + 'static) {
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

/// Reads a snapshot of `App` synchronously on the main thread (for NSMenuDelegate).
pub(crate) fn with_app<R>(read: impl FnOnce(&App) -> R) -> Option<R> {
    APP.with(|app| app.borrow().as_ref().map(read))
}

impl App {
    pub(crate) fn handle(&mut self, input: Input) {
        if let Input::Session(
            _,
            SessionEvent::ModelReply(ref reply) | SessionEvent::ModelAnswer(ref reply),
        ) = input
            && !reply.text.trim().is_empty()
        {
            self.record_reply(reply.clone());
        }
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
            let ms = asked.elapsed().as_millis() as u64;
            log!("first response after {ms} ms");
            stats::record_first_response_ms(ms);
        }
        let before = self.controller.state();
        let is_typed_submit = matches!(input, Input::User(UserEvent::SubmitText(_)));
        let is_user_cancel = matches!(input, Input::User(UserEvent::Escape))
            && matches!(
                before,
                State::Thinking | State::AwaitingApproval | State::Executing
            );
        let rejected_tool = if before == State::AwaitingApproval
            && let Input::User(UserEvent::Reject(step_id)) = input
        {
            self.controller
                .current_step()
                .filter(|step| step.id == step_id)
                .map(|step| step.request.tool.clone())
        } else {
            None
        };
        for effect in self.controller.handle(input) {
            self.perform(effect, is_typed_submit);
        }
        if is_user_cancel {
            stats::record_cancelled();
        }
        if let Some(tool) = rejected_tool {
            stats::record_tool_rejected(&tool);
        }
        let after = self.controller.state();
        if before != after {
            log!("{before:?} -> {after:?}");
            // The music winny paused for the conversation plays again.
            if after == State::Idle {
                audio::resume_players();
            }
            if matches!(before, State::Thinking | State::Executing)
                && matches!(after, State::Answer | State::Done)
            {
                stats::record_reply_completed();
            }
            // Replies are private, so only failures are logged.
            if after == State::Error {
                stats::record_error();
                log!("{}", self.controller.message());
            }
        }
        let waiting = (after == State::AwaitingApproval)
            .then(|| self.controller.current_step().map(|step| step.id))
            .flatten();
        if waiting != self.card.map(|(id, _)| id) {
            self.card = waiting.map(|id| (id, Instant::now()));
            if let Some(step_id) = waiting {
                schedule_card_refresh(step_id, READING_TIME);
                schedule_card_refresh(step_id, KEY_READING_TIME);
            }
        }
        self.hotkeys.claim_return(waiting.is_some());
        self.render();
    }

    fn render(&mut self) {
        let accept_state = match self.card {
            Some((_, since)) if since.elapsed() < READING_TIME => AcceptState::Locked,
            Some((_, since)) if since.elapsed() < KEY_READING_TIME => AcceptState::ClickReady,
            _ => AcceptState::KeyReady,
        };
        let vm =
            ViewModel::of_with_context(&self.controller, Some(&self.hotkey_label), accept_state);
        self.renderer.render(&vm);
    }

    fn record_reply(&mut self, reply: Reply) {
        if self.history.front().is_some_and(|r| r.text == reply.text) {
            return;
        }
        self.history.push_front(reply);
        self.history.truncate(HISTORY_LIMIT);
    }

    pub(crate) fn recent_replies(&self) -> Vec<String> {
        self.history.iter().map(|r| r.text.clone()).collect()
    }

    pub(crate) fn reopen_reply(&mut self, index: usize) {
        if let Some(reply) = self.history.get(index).cloned() {
            self.handle(Input::User(UserEvent::ShowReply(reply)));
        }
    }

    pub(crate) fn reload_hotkey(&mut self, hotkey: HotKey, label: String) {
        self.hotkeys.set_activation(hotkey);
        self.hotkey_label = label;
        self.render();
    }

    pub(crate) fn open_type_prompt(&mut self) {
        let placeholder = if self.controller.can_reply() {
            "Type your reply…"
        } else {
            "Ask winny anything…"
        };
        prompt_window::open(placeholder);
    }

    pub(crate) fn has_custom_overlay_position(&self) -> bool {
        self.renderer.has_custom_position()
    }

    pub(crate) fn reset_overlay_position(&mut self) {
        self.renderer.reset_position();
    }

    /// Accepts the card on screen, once it has been there long enough to be
    /// read: the second press of a double press, or a click meant for the
    /// card before, lands on the next card.
    pub(crate) fn accept_card(&mut self, by_keyboard: bool) {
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

    fn perform(&mut self, effect: Effect, is_typed_submit: bool) {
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
            Effect::OpenStats => stats_window::open(),
            Effect::AskModel(session, transcript) => {
                if is_typed_submit {
                    stats::record_typed_session();
                } else {
                    stats::record_voice_session();
                }
                self.asked = Some(Instant::now());
                self.brain.ask(session, transcript);
            }
            Effect::FollowUp(session, transcript) => {
                stats::record_follow_up();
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
        UiAction::TypeReply => on_main(|app| app.open_type_prompt()),
        UiAction::Dismiss => post(Input::User(UserEvent::Escape)),
        UiAction::OpenSettings => {
            post(Input::User(UserEvent::Escape));
            on_main(|_| settings_window::open(Purpose::Settings));
        }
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

fn schedule_card_refresh(step: StepId, after: Duration) {
    let fire = RcBlock::new(move |_| {
        on_main(move |app| {
            if app.card.is_some_and(|(id, _)| id == step) {
                app.render();
            }
        });
    });
    // SAFETY: the block is `'static` and runs on the main run loop.
    unsafe {
        NSTimer::scheduledTimerWithTimeInterval_repeats_block(after.as_secs_f64(), false, &fire)
    };
}

/// Runs winny as an accessory app until the process is terminated.
pub fn run() {
    stats::init_clock();
    let mtm = MainThreadMarker::new().expect("run() must be called on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    // `LSUIElement` covers the bundled app. This call also covers `cargo run`.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let brain = match Brain::new() {
        Ok(brain) => brain,
        Err(e) => return log!("cannot start the async runtime: {e}"),
    };
    let (hotkey, hotkey_label, needs_setup) = match settings() {
        Ok(settings) => {
            let needs_key = settings.config.needs_key();
            (settings.hotkey, settings.config.hotkey, needs_key)
        }
        Err(message) => {
            log!("{message} Using option+a until it is fixed.");
            (
                HotKey::new(Some(Modifiers::ALT), Code::KeyA),
                "option+a".into(),
                true,
            )
        }
    };
    APP.with(|slot| {
        *slot.borrow_mut() = Some(App {
            controller: SessionController::new(),
            renderer: MacRenderer::new(mtm, on_ui_action),
            hotkeys: Hotkeys::new(hotkey),
            hotkey_label,
            _status_bar: StatusBar::new(mtm),
            listener: Listener::default(),
            brain,
            asked: None,
            card: None,
            history: VecDeque::new(),
        });
    });
    // Queued, so the windows open once the run loop is running.
    on_main(|_| crate::tools::windows::webview::restore());
    if needs_setup {
        // Queued, so the window opens once the run loop is running.
        on_main(|_| settings_window::open(Purpose::Welcome));
    }
    log!("ready");
    app.run();
}
