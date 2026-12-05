//! The session controller: the only owner of the session state machine.
//!
//! Adapters send it [`Input`]s and perform the [`Effect`]s it returns. It is a
//! pure state machine, so it needs no OS, clock or thread to be tested.
//! A session is one trip from Idle back to Idle. It may hold a conversation of
//! several turns: after a reply, winny listens again until the model ends it.

#[cfg(target_os = "macos")]
pub mod hotkeys;

use std::collections::VecDeque;

use crate::config::settings::is_settings_request;
use crate::listen::chime::Chime;
use crate::stats::is_stats_request;
use crate::tools::{Risk, Status, ToolResult};
use crate::ui::presentation::{self, Choice, Presentation};

/// Identifies one session. Adapters echo it back on every event they send,
/// which lets the controller drop events from a cancelled session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(pub u64);

/// Identifies one proposed step. An approval is valid for exactly one id, so a
/// changed step (which gets a new id) needs a new approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StepId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Listening,
    Thinking,
    AwaitingApproval,
    Executing,
    /// A reply may be on screen and the microphone is open for what follows.
    FollowUp,
    Answer,
    Done,
    Error,
}

/// A tool call as the model proposed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRequest {
    /// Correlates the result with the model's call.
    pub call_id: String,
    pub tool: String,
    /// Raw arguments, passed to the tool unchanged.
    pub arguments: String,
    /// Short human-readable name of the action.
    pub title: String,
    /// The exact input the user sees before approving.
    pub input: String,
    pub risk: Risk,
    pub needs_approval: bool,
    pub reads_untrusted: bool,
    /// When true and every step in the turn succeeds, the session ends
    /// directly in `State::Done` without asking the model for a reply.
    pub finishes_silently: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: StepId,
    pub request: ToolRequest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepResult {
    pub call_id: String,
    pub result: ToolResult,
    /// Whether the tool that produced this result can carry untrusted data.
    pub reads_untrusted: bool,
}

/// Events caused directly by the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserEvent {
    /// Option+A.
    Hotkey,
    Escape,
    Accept(StepId),
    Reject(StepId),
    /// A suggested answer was clicked.
    Say(String),
    /// User typed a prompt or follow-up directly via keyboard.
    SubmitText(String),
    /// Reopen a previous reply from history.
    ShowReply(Reply),
    /// Stop listening, but keep the reply and the conversation.
    Mute,
}

/// What the model says, and how it wants it presented.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    pub look: Presentation,
}

impl From<&str> for Reply {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl From<String> for Reply {
    fn from(text: String) -> Self {
        Self {
            text,
            look: Presentation::default(),
        }
    }
}

/// Events reported by adapters on behalf of one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// The loudness step of the latest microphone buffer.
    AudioLevel(u8),
    /// The latest transcript of the whole utterance.
    Transcript(String),
    SilenceAfterSpeech,
    NoSpeechTimeout,
    /// The text the model has written so far in the pending request.
    ModelText(String),
    /// A reply that leaves the conversation open. It may be empty.
    ModelReply(Reply),
    /// The last reply: the conversation is over.
    ModelAnswer(Reply),
    /// The conversation is over and there is nothing to read.
    ModelDone,
    /// One model turn. Several requests form a step-by-step plan.
    ModelToolRequests(Vec<ToolRequest>),
    ToolFinished(StepResult),
    /// A failure or timeout. The message says what failed and what to do.
    Failed(String),
    DisplayTimerElapsed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    User(UserEvent),
    Session(SessionId, SessionEvent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Esc is claimed only while a session exists.
    RegisterEscape,
    UnregisterEscape,
    StartListening(SessionId),
    StopListening,
    /// Start a conversation with the transcript.
    AskModel(SessionId, String),
    /// Say something more in the current conversation.
    FollowUp(SessionId, String),
    ExecuteTool(SessionId, Step),
    /// Return the results of the last model turn and ask for the next one.
    ContinueModel(SessionId, Vec<StepResult>),
    /// Abort the in-flight model request and any running tool.
    Cancel(SessionId),
    StartDisplayTimer(SessionId, State),
    PlayChime(Chime),
    /// Report the display timer after this many seconds.
    DismissAfter(SessionId, u8),
    OpenSettings,
    OpenStats,
}

#[derive(Default)]
struct Session {
    id: u64,
    transcript: String,
    level: u8,
    pending: VecDeque<Step>,
    current: Option<Step>,
    results: Vec<StepResult>,
    /// The latest finished step, kept across model turns so its output can be
    /// read before the next approval.
    last_output: Option<(Step, ToolResult)>,
    message: String,
    /// The reply as it streams in, shown while the model writes.
    streamed: String,
    /// How the model presents the message on screen.
    look: Presentation,
    /// The model has not ended the conversation.
    open: bool,
    /// A step has read text that could carry injected instructions.
    holds_untrusted_text: bool,
    /// Whether every completed step of the current plan was a silent command
    /// that succeeded.
    turn_finishes_silently: bool,
}

pub struct SessionController {
    state: State,
    session: Session,
    last_session: u64,
    last_step: u64,
}

impl Default for SessionController {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionController {
    pub fn new() -> Self {
        Self {
            state: State::Idle,
            session: Session::default(),
            last_session: 0,
            last_step: 0,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// `None` while Idle.
    pub fn session_id(&self) -> Option<SessionId> {
        (self.state != State::Idle).then_some(SessionId(self.session.id))
    }

    pub fn transcript(&self) -> &str {
        &self.session.transcript
    }

    /// Microphone loudness step. Zero outside Listening.
    pub fn level(&self) -> u8 {
        match self.state {
            State::Listening | State::FollowUp => self.session.level,
            _ => 0,
        }
    }

    /// The answer, rejection report or error text.
    pub fn message(&self) -> &str {
        &self.session.message
    }

    /// What the model has written so far, while it is still writing.
    pub fn streamed(&self) -> &str {
        match self.state {
            State::Thinking => &self.session.streamed,
            _ => "",
        }
    }

    pub fn look(&self) -> &Presentation {
        &self.session.look
    }

    /// Whether the user may still answer in this conversation.
    pub fn can_reply(&self) -> bool {
        self.session.open && matches!(self.state, State::FollowUp | State::Answer)
    }

    /// The step awaiting approval or executing.
    pub fn current_step(&self) -> Option<&Step> {
        self.session.current.as_ref()
    }

    /// The most recently finished step of this session and its result.
    pub fn last_output(&self) -> Option<(&Step, &ToolResult)> {
        self.session
            .last_output
            .as_ref()
            .map(|(step, result)| (step, result))
    }

    pub fn holds_untrusted_text(&self) -> bool {
        self.session.holds_untrusted_text
    }

    pub fn handle(&mut self, input: Input) -> Vec<Effect> {
        let mut effects = Vec::new();
        match input {
            Input::User(event) => self.on_user(event, &mut effects),
            Input::Session(id, event) => {
                if self.session_id() == Some(id) {
                    self.on_session(event, &mut effects);
                }
            }
        }
        effects
    }

    fn on_user(&mut self, event: UserEvent, fx: &mut Vec<Effect>) {
        use State::*;
        match (event, self.state) {
            (UserEvent::Hotkey, Idle) => {
                fx.push(Effect::RegisterEscape);
                self.begin(fx);
            }
            (UserEvent::Hotkey, Listening) => self.send(fx),
            (UserEvent::Hotkey, FollowUp) => self.send_follow_up(fx),
            // The microphone closed on an open conversation: open it again.
            (UserEvent::Hotkey, Answer) if self.session.open => self.listen_again(fx),
            // Escape stays registered across "close, then Listening".
            (UserEvent::Hotkey, Answer | Done | Error) => self.begin(fx),
            (UserEvent::Hotkey, Thinking | AwaitingApproval | Executing) => {}

            (UserEvent::Escape, Idle) => {}
            (UserEvent::Escape, Listening | FollowUp) => {
                fx.push(Effect::StopListening);
                self.end(fx);
            }
            // Rejecting all steps is implied: the session and its queue end.
            (UserEvent::Escape, Thinking | AwaitingApproval | Executing) => {
                fx.push(Effect::Cancel(SessionId(self.session.id)));
                self.end(fx);
            }
            (UserEvent::Escape, Answer | Done | Error) => self.end(fx),

            (UserEvent::Say(text), FollowUp) => {
                fx.push(Effect::StopListening);
                self.say(text, fx);
            }
            (UserEvent::Say(text), Answer) if self.session.open => {
                self.new_turn();
                self.say(text, fx);
            }
            (UserEvent::SubmitText(text), state) => self.submit_text(text, state, fx),
            (UserEvent::ShowReply(reply), Idle | Answer | Done | Error) => {
                if self.state == Idle {
                    fx.push(Effect::RegisterEscape);
                }
                self.last_session += 1;
                self.session = Session {
                    id: self.last_session,
                    message: reply.text,
                    look: reply.look,
                    open: false,
                    ..Session::default()
                };
                self.state = State::Answer;
            }
            (UserEvent::Mute, FollowUp) => self.stop_waiting(fx),
            (UserEvent::Accept(id), AwaitingApproval) if self.is_current(id) => {
                self.execute(fx);
            }
            (UserEvent::Reject(id), AwaitingApproval) if self.is_current(id) => {
                self.reject(fx);
            }
            (
                UserEvent::Accept(_)
                | UserEvent::Reject(_)
                | UserEvent::Say(_)
                | UserEvent::ShowReply(_)
                | UserEvent::Mute,
                _,
            ) => {}
        }
    }

    fn on_session(&mut self, event: SessionEvent, fx: &mut Vec<Effect>) {
        use State::*;
        match (event, self.state) {
            (SessionEvent::AudioLevel(level), Listening | FollowUp) => self.session.level = level,
            (SessionEvent::Transcript(text), Listening | FollowUp) => {
                self.session.transcript = text;
            }
            (SessionEvent::SilenceAfterSpeech, FollowUp) => self.send_follow_up(fx),
            (SessionEvent::NoSpeechTimeout, FollowUp) => self.stop_waiting(fx),
            (SessionEvent::ModelText(text), Thinking) => self.session.streamed = text,
            (SessionEvent::ModelReply(mut reply), Thinking) => {
                self.sanitize_presentation(&mut reply.look);
                self.session.open = true;
                self.session.message = reply.text;
                self.session.look = reply.look;
                // Without a message there is nothing to keep on screen.
                if self.session.look.listen || self.session.message.is_empty() {
                    self.listen_again(fx);
                } else {
                    self.state = Answer;
                }
            }
            (SessionEvent::SilenceAfterSpeech, Listening) => self.send(fx),
            (SessionEvent::NoSpeechTimeout, Listening) => {
                fx.push(Effect::StopListening);
                self.end(fx);
            }
            (SessionEvent::ModelAnswer(mut reply), Thinking) => {
                self.sanitize_presentation(&mut reply.look);
                // A finished conversation gets out of the way once read.
                let dismiss = reply
                    .look
                    .dismiss_after
                    .or_else(|| presentation::reading_time(&reply.text));
                self.finish(Answer, reply.text, fx);
                if let Some(seconds) = dismiss {
                    fx.push(Effect::DismissAfter(SessionId(self.session.id), seconds));
                }
                self.session.look = reply.look;
            }
            (SessionEvent::ModelDone, Thinking) => self.finish(Done, String::new(), fx),
            (SessionEvent::ModelToolRequests(requests), Thinking) => self.plan(requests, fx),
            (SessionEvent::ToolFinished(result), Executing) => self.finish_step(result, fx),
            (SessionEvent::Failed(message), Listening | FollowUp | Thinking | Executing) => {
                self.session.open = false;
                if matches!(self.state, Listening | FollowUp) {
                    fx.push(Effect::StopListening);
                } else {
                    fx.push(Effect::Cancel(SessionId(self.session.id)));
                }
                self.session.pending.clear();
                self.session.current = None;
                self.show(Error, message, fx);
            }
            (SessionEvent::DisplayTimerElapsed, Answer | Done | Error) => self.end(fx),
            _ => {}
        }
    }

    fn begin(&mut self, fx: &mut Vec<Effect>) {
        self.last_session += 1;
        self.session = Session {
            id: self.last_session,
            ..Session::default()
        };
        self.state = State::Listening;
        fx.push(Effect::StartListening(SessionId(self.session.id)));
    }

    fn end(&mut self, fx: &mut Vec<Effect>) {
        self.state = State::Idle;
        self.session = Session::default();
        fx.push(Effect::UnregisterEscape);
    }

    fn send(&mut self, fx: &mut Vec<Effect>) {
        fx.push(Effect::StopListening);
        let text = self.session.transcript.trim().to_owned();
        if text.is_empty() {
            self.end(fx);
        } else if is_settings_request(&text) {
            // Handled here so that it works before any model is set up.
            fx.push(Effect::OpenSettings);
            self.end(fx);
        } else if is_stats_request(&text) {
            fx.push(Effect::OpenStats);
            self.end(fx);
        } else {
            self.think();
            fx.push(Effect::AskModel(SessionId(self.session.id), text));
        }
    }

    /// Opens the microphone for the next turn of the conversation.
    fn listen_again(&mut self, fx: &mut Vec<Effect>) {
        self.new_turn();
        self.state = State::FollowUp;
        fx.push(Effect::StartListening(SessionId(self.session.id)));
    }

    /// Each turn gets a new id, so that late events of the previous one are
    /// dropped.
    fn new_turn(&mut self) {
        self.last_session += 1;
        self.session.id = self.last_session;
        self.session.transcript.clear();
        self.session.level = 0;
    }

    fn submit_text(&mut self, raw: String, state: State, fx: &mut Vec<Effect>) {
        let text = raw.trim().to_owned();
        if text.is_empty() {
            return;
        }
        if is_settings_request(&text) || is_stats_request(&text) {
            if matches!(state, State::Listening | State::FollowUp) {
                fx.push(Effect::StopListening);
            }
            fx.push(if is_settings_request(&text) {
                Effect::OpenSettings
            } else {
                Effect::OpenStats
            });
            if state != State::Idle {
                self.end(fx);
            }
            return;
        }
        match state {
            State::FollowUp => {
                fx.push(Effect::StopListening);
                self.say(text, fx);
            }
            State::Answer if self.session.open => {
                self.new_turn();
                self.say(text, fx);
            }
            State::Listening => {
                fx.push(Effect::StopListening);
                self.think();
                fx.push(Effect::AskModel(SessionId(self.session.id), text));
            }
            State::Idle | State::Answer | State::Done | State::Error => {
                if state == State::Idle {
                    fx.push(Effect::RegisterEscape);
                }
                self.last_session += 1;
                self.session = Session {
                    id: self.last_session,
                    ..Session::default()
                };
                self.think();
                fx.push(Effect::AskModel(SessionId(self.session.id), text));
            }
            State::Thinking | State::AwaitingApproval | State::Executing => {}
        }
    }

    fn say(&mut self, text: String, fx: &mut Vec<Effect>) {
        self.think();
        fx.push(Effect::FollowUp(SessionId(self.session.id), text));
    }

    fn send_follow_up(&mut self, fx: &mut Vec<Effect>) {
        let text = self.session.transcript.trim().to_owned();
        if text.is_empty() {
            return self.stop_waiting(fx);
        }
        fx.push(Effect::StopListening);
        if is_settings_request(&text) {
            fx.push(Effect::OpenSettings);
            self.end(fx);
        } else if is_stats_request(&text) {
            fx.push(Effect::OpenStats);
            self.end(fx);
        } else {
            self.say(text, fx);
        }
    }

    /// Nothing more was said. A reply stays readable and the conversation can
    /// still be resumed; without one there is nothing left to show.
    fn stop_waiting(&mut self, fx: &mut Vec<Effect>) {
        fx.push(Effect::StopListening);
        if self.session.message.is_empty() {
            self.end(fx);
        } else {
            self.state = State::Answer;
        }
    }

    /// Shows the end of a conversation.
    fn finish(&mut self, state: State, message: String, fx: &mut Vec<Effect>) {
        self.session.open = false;
        self.show(state, message, fx);
    }

    fn show(&mut self, state: State, message: String, fx: &mut Vec<Effect>) {
        self.state = state;
        self.session.message = message;
        self.session.look = Presentation::default();
        // Only success without anything to read is announced by sound.
        if state == State::Done {
            fx.push(Effect::PlayChime(Chime::Done));
        }
        fx.push(Effect::StartDisplayTimer(SessionId(self.session.id), state));
    }

    fn plan(&mut self, requests: Vec<ToolRequest>, fx: &mut Vec<Effect>) {
        if requests.is_empty() {
            return self.finish(State::Done, String::new(), fx);
        }
        self.session.results.clear();
        self.session.turn_finishes_silently = true;
        for request in requests {
            self.last_step += 1;
            self.session.pending.push_back(Step {
                id: StepId(self.last_step),
                request,
            });
        }
        self.advance(fx);
    }

    /// Moves to the next queued step, or hands the results back to the model.
    fn advance(&mut self, fx: &mut Vec<Effect>) {
        match self.session.pending.pop_front() {
            Some(mut step) => {
                // The trust rule: once any untrusted content enters the session,
                // every subsequent tool call (read, write, or external) requires
                // explicit user approval.
                step.request.needs_approval |= self.session.holds_untrusted_text;
                let needs_approval = step.request.needs_approval;
                self.session.current = Some(step);
                if needs_approval {
                    self.state = State::AwaitingApproval;
                } else {
                    self.execute(fx);
                }
            }
            None => {
                self.session.current = None;
                if self.session.turn_finishes_silently && !self.session.results.is_empty() {
                    self.finish(State::Done, String::new(), fx);
                } else {
                    self.think();
                    // The results stay readable until the next plan replaces them.
                    fx.push(Effect::ContinueModel(
                        SessionId(self.session.id),
                        self.session.results.clone(),
                    ));
                }
            }
        }
    }

    fn execute(&mut self, fx: &mut Vec<Effect>) {
        if let Some(step) = &self.session.current {
            self.state = State::Executing;
            fx.push(Effect::ExecuteTool(
                SessionId(self.session.id),
                step.clone(),
            ));
        }
    }

    fn finish_step(&mut self, mut result: StepResult, fx: &mut Vec<Effect>) {
        let Some(step) = &self.session.current else {
            return;
        };
        // A late result of an earlier step must not complete this one.
        if step.request.call_id != result.call_id {
            return;
        }
        result.reads_untrusted |= step.request.reads_untrusted;
        self.session.holds_untrusted_text |= result.reads_untrusted;
        self.session.turn_finishes_silently &=
            step.request.finishes_silently && result.result.status == Status::Ok;
        self.session.last_output = Some((step.clone(), result.result.clone()));
        self.session.results.push(result);
        self.advance(fx);
    }

    /// Strips active navigation and speech-injection buttons from replies once
    /// untrusted content has entered the session, so injected instructions
    /// cannot plant click-to-exfiltrate links or forged follow-up commands.
    fn sanitize_presentation(&self, look: &mut Presentation) {
        if !self.session.holds_untrusted_text {
            return;
        }
        if let Some(buttons) = &mut look.buttons {
            buttons.retain(|b| {
                !matches!(
                    b,
                    Choice::OpenLink { .. } | Choice::Search { .. } | Choice::Say(_)
                )
            });
        }
    }

    /// Rejecting drops the step and all that follow, and winny gets out of
    /// the way: there is nothing more to read.
    fn reject(&mut self, fx: &mut Vec<Effect>) {
        self.session.current = None;
        self.session.pending.clear();
        self.end(fx);
    }

    /// Waits for the model, with nothing of its next reply written yet.
    fn think(&mut self) {
        self.state = State::Thinking;
        self.session.streamed.clear();
    }

    fn is_current(&self, id: StepId) -> bool {
        self.session.current.as_ref().is_some_and(|s| s.id == id)
    }
}

#[cfg(test)]
mod tests;
