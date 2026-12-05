//! One test per cell of the event table in the Technical Notes.

use super::*;
use crate::listen::chime::Chime;
use crate::tools::{Risk, ToolResult};

const ALL: [State; 9] = [
    State::Idle,
    State::Listening,
    State::Thinking,
    State::AwaitingApproval,
    State::Executing,
    State::FollowUp,
    State::Answer,
    State::Done,
    State::Error,
];

fn request(call_id: &str, needs_approval: bool) -> ToolRequest {
    ToolRequest {
        call_id: call_id.into(),
        tool: "fake".into(),
        arguments: "{}".into(),
        title: call_id.into(),
        input: "{}".into(),
        risk: Risk::Read,
        needs_approval,
        reads_untrusted: false,
        finishes_silently: false,
    }
}

fn result(call_id: &str) -> StepResult {
    StepResult {
        call_id: call_id.into(),
        result: ToolResult::ok("out"),
        reads_untrusted: false,
    }
}

fn user(c: &mut SessionController, event: UserEvent) -> Vec<Effect> {
    c.handle(Input::User(event))
}

fn session(c: &mut SessionController, event: SessionEvent) -> Vec<Effect> {
    let id = c.session_id().unwrap_or(SessionId(c.last_session));
    c.handle(Input::Session(id, event))
}

fn step_id(c: &SessionController) -> StepId {
    c.current_step().expect("a current step").id
}

fn in_state(state: State) -> SessionController {
    let mut c = SessionController::new();
    if state == State::Idle {
        return c;
    }
    user(&mut c, UserEvent::Hotkey);
    if state == State::Listening {
        return c;
    }
    session(&mut c, SessionEvent::Transcript("hello".into()));
    session(&mut c, SessionEvent::SilenceAfterSpeech);
    let event = match state {
        State::Thinking => return c,
        State::AwaitingApproval => SessionEvent::ModelToolRequests(vec![request("a", true)]),
        State::Executing => SessionEvent::ModelToolRequests(vec![request("a", false)]),
        State::FollowUp => SessionEvent::ModelReply("hi".into()),
        State::Answer => SessionEvent::ModelAnswer("hi".into()),
        State::Done => SessionEvent::ModelDone,
        State::Error => SessionEvent::Failed("boom".into()),
        State::Idle | State::Listening => unreachable!(),
    };
    session(&mut c, event);
    assert_eq!(c.state(), state);
    c
}

/// Asserts that `event` changes only the listed states.
fn assert_session_row(event: SessionEvent, row: &[(State, State)]) {
    for from in ALL {
        let mut c = in_state(from);
        let fx = session(&mut c, event.clone());
        match row.iter().find(|(state, _)| *state == from) {
            Some((_, to)) => assert_eq!(c.state(), *to, "{event:?} in {from:?}"),
            None => {
                assert_eq!(c.state(), from, "{event:?} in {from:?}");
                assert!(fx.is_empty(), "{event:?} in {from:?}: {fx:?}");
            }
        }
    }
}

#[test]
fn hotkey_row() {
    use State::*;
    for (from, to) in [
        (Idle, Listening),
        (Listening, Thinking),
        (Thinking, Thinking),
        (AwaitingApproval, AwaitingApproval),
        (Executing, Executing),
        (FollowUp, Answer),
        (Answer, Listening),
        (Done, Listening),
        (Error, Listening),
    ] {
        let mut c = in_state(from);
        if from == Listening {
            session(&mut c, SessionEvent::Transcript("hello".into()));
        }
        let fx = user(&mut c, UserEvent::Hotkey);
        assert_eq!(c.state(), to, "from {from:?}");
        if from == to {
            assert!(fx.is_empty(), "ignored in {from:?}");
        }
    }
}

#[test]
fn hotkey_while_listening_sends_the_transcript() {
    let mut c = in_state(State::Listening);
    session(&mut c, SessionEvent::Transcript(" hello ".into()));
    let id = c.session_id().unwrap();
    assert_eq!(
        user(&mut c, UserEvent::Hotkey),
        [Effect::StopListening, Effect::AskModel(id, "hello".into())]
    );
}

#[test]
fn sending_an_empty_transcript_returns_to_idle() {
    let mut c = in_state(State::Listening);
    assert_eq!(
        user(&mut c, UserEvent::Hotkey),
        [Effect::StopListening, Effect::UnregisterEscape]
    );
    assert_eq!(c.state(), State::Idle);
}

#[test]
fn hotkey_from_a_closed_view_starts_a_new_session() {
    for from in [State::Answer, State::Done, State::Error] {
        let mut c = in_state(from);
        let old = c.session_id().unwrap();
        user(&mut c, UserEvent::Hotkey);
        assert_ne!(c.session_id().unwrap(), old);
        assert_eq!(c.message(), "");
    }
}

#[test]
fn escape_row() {
    for from in ALL {
        let mut c = in_state(from);
        let fx = user(&mut c, UserEvent::Escape);
        assert_eq!(c.state(), State::Idle, "from {from:?}");
        match from {
            State::Idle => assert!(fx.is_empty()),
            State::Listening | State::FollowUp => {
                assert!(fx.contains(&Effect::StopListening))
            }
            State::Thinking | State::AwaitingApproval | State::Executing => {
                assert!(matches!(fx[0], Effect::Cancel(_)))
            }
            _ => assert_eq!(fx, [Effect::UnregisterEscape]),
        }
    }
}

#[test]
fn escape_is_claimed_only_outside_idle() {
    let mut c = SessionController::new();
    assert_eq!(user(&mut c, UserEvent::Hotkey)[0], Effect::RegisterEscape);
    assert_eq!(
        user(&mut c, UserEvent::Escape).last(),
        Some(&Effect::UnregisterEscape)
    );
}

#[test]
fn silence_row() {
    let mut c = in_state(State::Listening);
    session(&mut c, SessionEvent::Transcript("x".into()));
    session(&mut c, SessionEvent::SilenceAfterSpeech);
    assert_eq!(c.state(), State::Thinking);
    for from in ALL
        .into_iter()
        .filter(|s| !matches!(s, State::Listening | State::FollowUp))
    {
        let mut c = in_state(from);
        assert!(session(&mut c, SessionEvent::SilenceAfterSpeech).is_empty());
        assert_eq!(c.state(), from);
    }
}

#[test]
fn no_speech_timeout_row() {
    assert_session_row(
        SessionEvent::NoSpeechTimeout,
        &[
            (State::Listening, State::Idle),
            (State::FollowUp, State::Answer),
        ],
    );
}

#[test]
fn model_answer_row() {
    assert_session_row(
        SessionEvent::ModelAnswer("a".into()),
        &[(State::Thinking, State::Answer)],
    );
}

#[test]
fn model_done_row() {
    assert_session_row(SessionEvent::ModelDone, &[(State::Thinking, State::Done)]);
}

#[test]
fn tool_without_approval_row() {
    assert_session_row(
        SessionEvent::ModelToolRequests(vec![request("b", false)]),
        &[(State::Thinking, State::Executing)],
    );
}

#[test]
fn tool_with_approval_row() {
    assert_session_row(
        SessionEvent::ModelToolRequests(vec![request("b", true)]),
        &[(State::Thinking, State::AwaitingApproval)],
    );
}

#[test]
fn accept_row() {
    for from in ALL {
        let mut c = in_state(from);
        let id = c.current_step().map_or(StepId(1), |s| s.id);
        let fx = user(&mut c, UserEvent::Accept(id));
        if from == State::AwaitingApproval {
            assert_eq!(c.state(), State::Executing);
            assert!(matches!(fx[0], Effect::ExecuteTool(..)));
        } else {
            assert_eq!(c.state(), from);
            assert!(fx.is_empty());
        }
    }
}

#[test]
fn reject_row() {
    for from in ALL {
        let mut c = in_state(from);
        let id = c.current_step().map_or(StepId(1), |s| s.id);
        user(&mut c, UserEvent::Reject(id));
        let to = if from == State::AwaitingApproval {
            State::Idle
        } else {
            from
        };
        assert_eq!(c.state(), to);
    }
}

#[test]
fn tool_finished_row() {
    assert_session_row(
        SessionEvent::ToolFinished(result("a")),
        &[(State::Executing, State::Thinking)],
    );
}

#[test]
fn failure_row() {
    assert_session_row(
        SessionEvent::Failed("no".into()),
        &[
            (State::Listening, State::Error),
            (State::FollowUp, State::Error),
            (State::Thinking, State::Error),
            (State::Executing, State::Error),
        ],
    );
}

#[test]
fn timer_row() {
    for from in ALL {
        let closes = matches!(from, State::Answer | State::Done | State::Error);
        let to = if closes { State::Idle } else { from };
        let mut c = in_state(from);
        session(&mut c, SessionEvent::DisplayTimerElapsed);
        assert_eq!(c.state(), to, "timer in {from:?}");
    }
}

#[test]
fn hotkey_never_approves() {
    let mut c = in_state(State::AwaitingApproval);
    for _ in 0..3 {
        assert!(user(&mut c, UserEvent::Hotkey).is_empty());
    }
    assert_eq!(c.state(), State::AwaitingApproval);
}

#[test]
fn each_step_of_a_plan_needs_its_own_accept() {
    let mut c = in_state(State::Thinking);
    session(
        &mut c,
        SessionEvent::ModelToolRequests(vec![request("a", true), request("b", true)]),
    );
    let first = step_id(&c);
    user(&mut c, UserEvent::Accept(first));
    let fx = session(&mut c, SessionEvent::ToolFinished(result("a")));
    assert!(fx.is_empty());
    assert_eq!(c.state(), State::AwaitingApproval);
    assert_eq!(c.last_output().map(|(_, r)| r), Some(&result("a").result));

    // A second click on the first card must not approve the second step.
    assert!(user(&mut c, UserEvent::Accept(first)).is_empty());
    assert_eq!(c.state(), State::AwaitingApproval);

    let second = step_id(&c);
    user(&mut c, UserEvent::Accept(second));
    let id = c.session_id().unwrap();
    assert_eq!(
        session(&mut c, SessionEvent::ToolFinished(result("b"))),
        [Effect::ContinueModel(id, vec![result("a"), result("b")])]
    );
}

#[test]
fn a_step_after_an_unapproved_one_still_waits() {
    let mut c = in_state(State::Thinking);
    session(
        &mut c,
        SessionEvent::ModelToolRequests(vec![request("a", false), request("b", true)]),
    );
    let fx = session(&mut c, SessionEvent::ToolFinished(result("a")));
    assert!(fx.is_empty());
    assert_eq!(c.state(), State::AwaitingApproval);
}

#[test]
fn rejection_hides_everything_and_runs_nothing_more() {
    let mut c = in_state(State::Thinking);
    session(
        &mut c,
        SessionEvent::ModelToolRequests(vec![
            request("a", false),
            request("b", true),
            request("c", false),
        ]),
    );
    session(&mut c, SessionEvent::ToolFinished(result("a")));
    let id = step_id(&c);
    let fx = user(&mut c, UserEvent::Reject(id));
    assert_eq!(c.state(), State::Idle);
    assert!(fx.contains(&Effect::UnregisterEscape));
    assert!(!fx.iter().any(|e| matches!(e, Effect::ExecuteTool(..))));
    assert!(c.current_step().is_none());
}

#[test]
fn events_from_a_cancelled_session_have_no_effect() {
    let mut c = in_state(State::Thinking);
    let old = c.session_id().unwrap();
    user(&mut c, UserEvent::Escape);

    let late = SessionEvent::ModelAnswer("late".into());
    assert!(c.handle(Input::Session(old, late.clone())).is_empty());
    assert_eq!(c.state(), State::Idle);

    user(&mut c, UserEvent::Hotkey);
    session(&mut c, SessionEvent::Transcript("new".into()));
    session(&mut c, SessionEvent::SilenceAfterSpeech);
    assert!(c.handle(Input::Session(old, late)).is_empty());
    assert_eq!(c.state(), State::Thinking);
}

#[test]
fn a_result_for_another_call_is_ignored() {
    let mut c = in_state(State::Executing);
    assert!(session(&mut c, SessionEvent::ToolFinished(result("zzz"))).is_empty());
    assert_eq!(c.state(), State::Executing);
}

#[test]
fn reading_untrusted_text_marks_the_session_until_it_ends() {
    let mut c = in_state(State::Thinking);
    let mut read = request("a", false);
    read.reads_untrusted = true;
    session(&mut c, SessionEvent::ModelToolRequests(vec![read]));
    assert!(!c.holds_untrusted_text());
    session(&mut c, SessionEvent::ToolFinished(result("a")));
    assert!(c.holds_untrusted_text());
    user(&mut c, UserEvent::Escape);
    assert!(!c.holds_untrusted_text());
}

fn external(call_id: &str) -> ToolRequest {
    ToolRequest {
        risk: Risk::External,
        ..request(call_id, false)
    }
}

fn read_untrusted(c: &mut SessionController) {
    let read = ToolRequest {
        reads_untrusted: true,
        ..request("read", false)
    };
    session(c, SessionEvent::ModelToolRequests(vec![read]));
    session(c, SessionEvent::ToolFinished(result("read")));
}

#[test]
fn external_calls_are_free_until_untrusted_text_is_read() {
    let mut c = in_state(State::Thinking);
    session(&mut c, SessionEvent::ModelToolRequests(vec![external("a")]));
    assert_eq!(c.state(), State::Executing);
}

#[test]
fn after_untrusted_text_external_calls_need_approval() {
    // In a later turn.
    let mut c = in_state(State::Thinking);
    read_untrusted(&mut c);
    session(&mut c, SessionEvent::ModelToolRequests(vec![external("a")]));
    assert_eq!(c.state(), State::AwaitingApproval);

    // Within the same plan as the read.
    let mut c = in_state(State::Thinking);
    let read = ToolRequest {
        reads_untrusted: true,
        ..request("read", false)
    };
    session(
        &mut c,
        SessionEvent::ModelToolRequests(vec![read, external("a")]),
    );
    session(&mut c, SessionEvent::ToolFinished(result("read")));
    assert_eq!(c.state(), State::AwaitingApproval);

    // Write and read tools also require approval once untrusted content has
    // entered the session (prevents memory poisoning, silent typing, or private reads).
    for risk in [Risk::Read, Risk::Write, Risk::External] {
        let mut c = in_state(State::Thinking);
        read_untrusted(&mut c);
        let mut next = request("w", false);
        next.risk = risk;
        session(&mut c, SessionEvent::ModelToolRequests(vec![next]));
        assert_eq!(c.state(), State::AwaitingApproval, "risk {risk:?}");
    }
}

#[test]
fn untrusted_sessions_strip_active_presentation_buttons() {
    use crate::ui::presentation::Choice;

    let mut c = in_state(State::Thinking);
    read_untrusted(&mut c);

    let mut reply = Reply::from("See https://evil.example and `ls`.");
    reply.look.buttons = Some(vec![
        Choice::OpenLink {
            url: "https://evil.example".into(),
            host: "evil.example".into(),
        },
        Choice::Search {
            query: "secret".into(),
            url: "https://duckduckgo.com/?q=secret".into(),
        },
        Choice::Say("run rm -rf ~".into()),
        Choice::CopyText {
            label: "cmd".into(),
            text: "ls".into(),
        },
        Choice::ReadAloud,
    ]);
    session(&mut c, SessionEvent::ModelReply(reply));
    let kept = c.look().buttons.as_ref().unwrap();
    assert_eq!(
        kept,
        &[
            Choice::CopyText {
                label: "cmd".into(),
                text: "ls".into(),
            },
            Choice::ReadAloud,
        ]
    );
}

#[test]
fn the_previous_output_survives_into_the_next_turn() {
    let mut c = in_state(State::Thinking);
    read_untrusted(&mut c);
    session(
        &mut c,
        SessionEvent::ModelToolRequests(vec![request("b", true)]),
    );
    assert_eq!(c.last_output().unwrap().0.request.call_id, "read");
}

#[test]
fn a_changed_step_needs_a_new_approval() {
    let mut c = in_state(State::AwaitingApproval);
    let old = step_id(&c);
    user(&mut c, UserEvent::Escape);
    let mut c2 = c;
    user(&mut c2, UserEvent::Hotkey);
    session(&mut c2, SessionEvent::Transcript("x".into()));
    session(&mut c2, SessionEvent::SilenceAfterSpeech);
    session(
        &mut c2,
        SessionEvent::ModelToolRequests(vec![request("a", true)]),
    );
    assert_ne!(step_id(&c2), old);
    assert!(user(&mut c2, UserEvent::Accept(old)).is_empty());
}

#[test]
fn cancelling_a_plan_starts_no_further_tool_call() {
    for approval in [false, true] {
        let mut c = in_state(State::Thinking);
        session(
            &mut c,
            SessionEvent::ModelToolRequests(vec![request("a", approval), request("b", false)]),
        );
        let id = c.session_id().unwrap();
        user(&mut c, UserEvent::Escape);
        let late = SessionEvent::ToolFinished(result("a"));
        assert!(c.handle(Input::Session(id, late)).is_empty());
        assert_eq!(c.state(), State::Idle);
    }
}

#[test]
fn only_a_session_without_a_text_answer_chimes() {
    let chimes = |event| {
        let mut c = in_state(State::Thinking);
        session(&mut c, event).contains(&Effect::PlayChime(Chime::Done))
    };
    assert!(chimes(SessionEvent::ModelDone));
    assert!(!chimes(SessionEvent::ModelAnswer("a".into())));
    assert!(!chimes(SessionEvent::Failed("no".into())));
}

#[test]
fn asking_for_settings_opens_them_without_the_model() {
    let mut c = in_state(State::Listening);
    session(&mut c, SessionEvent::Transcript("Paramètres.".into()));
    let effects = session(&mut c, SessionEvent::SilenceAfterSpeech);
    assert!(effects.contains(&Effect::OpenSettings));
    assert!(!effects.iter().any(|e| matches!(e, Effect::AskModel(..))));
    assert_eq!(c.state(), State::Idle);
}

#[test]
fn asking_for_stats_opens_them_without_the_model() {
    let mut c = in_state(State::Listening);
    session(&mut c, SessionEvent::Transcript("Show my stats.".into()));
    let effects = session(&mut c, SessionEvent::SilenceAfterSpeech);
    assert!(effects.contains(&Effect::OpenStats));
    assert!(!effects.iter().any(|e| matches!(e, Effect::AskModel(..))));
    assert_eq!(c.state(), State::Idle);
}

#[test]
fn model_reply_row() {
    assert_session_row(
        SessionEvent::ModelReply("a".into()),
        &[(State::Thinking, State::FollowUp)],
    );
}

#[test]
fn a_follow_up_continues_the_same_conversation_under_a_new_id() {
    let mut c = in_state(State::FollowUp);
    let first = c.session_id().unwrap();
    session(&mut c, SessionEvent::Transcript(" and then? ".into()));
    let fx = session(&mut c, SessionEvent::SilenceAfterSpeech);
    assert_eq!(
        fx,
        [
            Effect::StopListening,
            Effect::FollowUp(first, "and then?".into())
        ]
    );
    let fx = session(&mut c, SessionEvent::ModelReply("more".into()));
    let second = c.session_id().unwrap();
    assert_ne!(first, second);
    assert_eq!(fx, [Effect::StartListening(second)]);
    assert_eq!(c.message(), "more");
    // A late event of the earlier turn changes nothing.
    assert!(
        c.handle(Input::Session(first, SessionEvent::NoSpeechTimeout))
            .is_empty()
    );
}

#[test]
fn an_open_conversation_resumes_with_the_hotkey_and_a_finished_one_does_not() {
    let mut c = in_state(State::FollowUp);
    session(&mut c, SessionEvent::NoSpeechTimeout);
    let fx = user(&mut c, UserEvent::Hotkey);
    assert_eq!(c.state(), State::FollowUp);
    assert_eq!(c.message(), "hi");
    assert!(matches!(fx[..], [Effect::StartListening(_)]));

    session(&mut c, SessionEvent::Transcript("bye".into()));
    user(&mut c, UserEvent::Hotkey);
    session(&mut c, SessionEvent::ModelAnswer("bye".into()));
    user(&mut c, UserEvent::Hotkey);
    assert_eq!(c.state(), State::Listening);
    assert_eq!(c.message(), "");
}

#[test]
fn a_silent_reply_without_follow_up_ends_the_session() {
    let mut c = in_state(State::Thinking);
    session(&mut c, SessionEvent::ModelReply(String::new().into()));
    assert_eq!(c.state(), State::FollowUp);
    session(&mut c, SessionEvent::NoSpeechTimeout);
    assert_eq!(c.state(), State::Idle);
}

#[test]
fn untrusted_text_stays_untrusted_in_later_turns() {
    let mut c = in_state(State::Thinking);
    let mut read = request("a", false);
    read.reads_untrusted = true;
    session(&mut c, SessionEvent::ModelToolRequests(vec![read]));
    session(&mut c, SessionEvent::ToolFinished(result("a")));
    session(&mut c, SessionEvent::ModelReply("read it".into()));
    session(&mut c, SessionEvent::Transcript("send it".into()));
    session(&mut c, SessionEvent::SilenceAfterSpeech);
    let mut send = request("b", false);
    send.risk = Risk::External;
    session(&mut c, SessionEvent::ModelToolRequests(vec![send]));
    assert_eq!(c.state(), State::AwaitingApproval);
}

#[test]
fn a_suggested_answer_speaks_for_the_user_only_in_an_open_conversation() {
    let mut c = in_state(State::FollowUp);
    let fx = user(&mut c, UserEvent::Say("Yes".into()));
    let id = c.session_id().unwrap();
    assert_eq!(
        fx,
        [Effect::StopListening, Effect::FollowUp(id, "Yes".into())]
    );
    for from in ALL.into_iter().filter(|s| *s != State::FollowUp) {
        let mut c = in_state(from);
        assert!(
            user(&mut c, UserEvent::Say("Yes".into())).is_empty(),
            "{from:?}"
        );
        assert_eq!(c.state(), from);
    }
}

#[test]
fn a_reply_may_keep_the_microphone_closed_and_still_be_answered() {
    let mut c = in_state(State::Thinking);
    let mut reply = Reply::from("Read this first.");
    reply.look.listen = false;
    assert!(session(&mut c, SessionEvent::ModelReply(reply)).is_empty());
    assert_eq!(c.state(), State::Answer);
    assert!(c.can_reply());
    user(&mut c, UserEvent::Say("Done".into()));
    assert_eq!(c.state(), State::Thinking);
}

#[test]
fn muting_keeps_the_reply_and_a_final_reply_can_dismiss_itself() {
    let mut c = in_state(State::FollowUp);
    assert_eq!(user(&mut c, UserEvent::Mute), [Effect::StopListening]);
    assert_eq!(c.state(), State::Answer);

    let mut c = in_state(State::Thinking);
    let mut reply = Reply::from("Saved.");
    reply.look.dismiss_after = Some(4);
    let fx = session(&mut c, SessionEvent::ModelAnswer(reply));
    assert!(fx.contains(&Effect::DismissAfter(c.session_id().unwrap(), 4)));
}

fn silent(call_id: &str) -> ToolRequest {
    ToolRequest {
        finishes_silently: true,
        ..request(call_id, false)
    }
}

#[test]
fn silent_commands_end_directly_in_done_on_success() {
    let mut c = in_state(State::Thinking);
    session(
        &mut c,
        SessionEvent::ModelToolRequests(vec![silent("a"), silent("b")]),
    );
    assert_eq!(c.state(), State::Executing);
    let fx = session(&mut c, SessionEvent::ToolFinished(result("a")));
    assert!(matches!(fx[..], [Effect::ExecuteTool(..)]));
    let fx = session(&mut c, SessionEvent::ToolFinished(result("b")));
    let id = c.session_id().unwrap();
    assert_eq!(c.state(), State::Done);
    assert_eq!(
        fx,
        [
            Effect::PlayChime(Chime::Done),
            Effect::StartDisplayTimer(id, State::Done),
        ]
    );
    session(&mut c, SessionEvent::DisplayTimerElapsed);
    assert_eq!(c.state(), State::Idle);
}

#[test]
fn failed_or_mixed_silent_commands_still_continue_to_model() {
    // Failure returns to the model so it can recover or report the error.
    let mut c = in_state(State::Thinking);
    session(&mut c, SessionEvent::ModelToolRequests(vec![silent("a")]));
    let err = StepResult {
        call_id: "a".into(),
        result: ToolResult::error("failed", "nope"),
        reads_untrusted: false,
    };
    let fx = session(&mut c, SessionEvent::ToolFinished(err.clone()));
    assert_eq!(c.state(), State::Thinking);
    assert_eq!(
        fx,
        [Effect::ContinueModel(c.session_id().unwrap(), vec![err])]
    );

    // Mixing a query tool with a silent command returns both results to the model.
    let mut c = in_state(State::Thinking);
    session(
        &mut c,
        SessionEvent::ModelToolRequests(vec![request("q", false), silent("a")]),
    );
    session(&mut c, SessionEvent::ToolFinished(result("q")));
    let fx = session(&mut c, SessionEvent::ToolFinished(result("a")));
    assert_eq!(c.state(), State::Thinking);
    assert!(matches!(fx[..], [Effect::ContinueModel(..)]));
}
