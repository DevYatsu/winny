//! The view model: what the UI shows, independent of how any OS draws it.
//!
//! The main loop builds a [`ViewModel`] and hands it to a [`Renderer`]. A
//! renderer draws only what the view model describes.

use super::reveal::reveal;
use super::session::{SessionController, State, Step, StepId};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    /// A waveform at `level`, from zero to [`super::level::STEPS`].
    Voice {
        level: u8,
    },
    Waiting,
    Approval,
    Reply,
    Check,
    Warning,
}

/// The small floating overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct Hud {
    pub icon: Icon,
    pub caption: Option<String>,
    /// Read by screen readers in place of the icon.
    pub accessibility_label: String,
}

/// What a click in the UI asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum UiAction {
    Copy(String),
    Close,
    Accept(StepId),
    Reject(StepId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    /// A word, never only an icon.
    pub label: &'static str,
    /// Read by screen readers.
    pub accessibility_label: &'static str,
    pub action: UiAction,
}

/// How a sheet's body is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Plain,
    /// The model's answer.
    Markdown,
    /// Input that would run: every character as it is, in a fixed-width font
    /// and in strict left-to-right order.
    Exact,
}

/// The panel that replaces the HUD when there is something to read: an
/// optional heading, scrollable text and buttons.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub heading: String,
    /// Output of the previous step, shown above the body.
    pub context: Option<String>,
    pub body: String,
    pub format: Format,
    pub buttons: Vec<Button>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewModel {
    pub hud: Option<Hud>,
    pub sheet: Option<Sheet>,
}

impl ViewModel {
    /// Describes the current session. Idle shows nothing.
    pub fn of(controller: &SessionController) -> Self {
        let (icon, label) = match controller.state() {
            State::Idle => return Self::default(),
            State::Listening => (
                Icon::Voice {
                    level: controller.level(),
                },
                "winny is listening",
            ),
            State::FollowUp => (
                Icon::Voice {
                    level: controller.level(),
                },
                "winny is listening for your reply",
            ),
            State::Thinking | State::Executing => (Icon::Waiting, "winny is working"),
            State::AwaitingApproval => (Icon::Approval, "winny is waiting for your approval"),
            State::Answer => (Icon::Reply, "winny answered"),
            State::Done => (Icon::Check, "winny is done"),
            State::Error => (Icon::Warning, "winny failed"),
        };
        let sheet = match controller.state() {
            // The open microphone is said in words: the reply covers the HUD.
            State::FollowUp if !controller.message().is_empty() => Some(bubble(
                "Listening… reply, or press Esc",
                controller.message(),
                Format::Markdown,
            )),
            // The answer speaks for itself: a title would only take room.
            State::Answer => Some(bubble("", controller.message(), Format::Markdown)),
            State::Error => Some(bubble(
                "Something went wrong",
                controller.message(),
                Format::Plain,
            )),
            State::AwaitingApproval => controller.current_step().map(|step| card(controller, step)),
            _ => None,
        };
        let caption = match controller.state() {
            State::Executing => controller.current_step().map(|s| s.request.title.clone()),
            _ => None,
        };
        Self {
            hud: Some(Hud {
                icon,
                caption,
                accessibility_label: label.into(),
            }),
            sheet,
        }
    }
}

/// The approval card for one step.
fn card(controller: &SessionController, step: &Step) -> Sheet {
    let request = &step.request;
    let context = controller.last_output().map(|(done, result)| {
        let text = match &result.message {
            Some(message) => format!("failed: {message}\n{}", result.content),
            None => result.content.clone(),
        };
        format!(
            "Result of “{}”:\n{}",
            done.request.title,
            reveal(&text).replace("↵\n", "\n")
        )
    });
    Sheet {
        heading: format!("{}? ({})", request.title, request.risk.label()),
        context,
        body: reveal(&request.input),
        format: Format::Exact,
        buttons: vec![
            Button {
                label: "Reject",
                accessibility_label: "Reject this step and all that follow",
                action: UiAction::Reject(step.id),
            },
            Button {
                label: "Accept",
                accessibility_label: "Accept and run this step",
                action: UiAction::Accept(step.id),
            },
        ],
    }
}

fn bubble(heading: &str, text: &str, format: Format) -> Sheet {
    Sheet {
        heading: heading.into(),
        context: None,
        body: text.into(),
        format,
        buttons: vec![
            Button {
                label: "Copy",
                accessibility_label: "Copy this text",
                action: UiAction::Copy(text.into()),
            },
            Button {
                label: "Close",
                accessibility_label: "Close this message",
                action: UiAction::Close,
            },
        ],
    }
}

/// UI port. Each operating system provides one implementation.
pub trait Renderer {
    fn render(&mut self, view: &ViewModel);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::session::{Input, SessionEvent, ToolRequest, UserEvent};
    use crate::core::tool::Risk;

    #[test]
    fn the_hud_follows_the_session() {
        let mut c = SessionController::new();
        assert_eq!(ViewModel::of(&c), ViewModel::default());
        c.handle(Input::User(UserEvent::Hotkey));
        assert_eq!(
            ViewModel::of(&c).hud.map(|h| h.icon),
            Some(Icon::Voice { level: 0 })
        );
        c.handle(Input::User(UserEvent::Escape));
        assert_eq!(ViewModel::of(&c), ViewModel::default());
    }

    #[test]
    fn answers_and_errors_use_the_same_bubble() {
        for (event, heading) in [
            (SessionEvent::ModelAnswer("text".into()), ""),
            (SessionEvent::Failed("text".into()), "Something went wrong"),
        ] {
            let mut c = SessionController::new();
            c.handle(Input::User(UserEvent::Hotkey));
            let id = c.session_id().unwrap();
            c.handle(Input::Session(id, SessionEvent::Transcript("q".into())));
            c.handle(Input::User(UserEvent::Hotkey));
            c.handle(Input::Session(id, event));
            let sheet = ViewModel::of(&c).sheet.unwrap();
            assert_eq!(
                (sheet.heading.as_str(), sheet.body.as_str()),
                (heading, "text")
            );
            let labels: Vec<_> = sheet.buttons.iter().map(|b| b.label).collect();
            assert_eq!(labels, ["Copy", "Close"]);
        }
    }

    #[test]
    fn the_approval_card_shows_the_exact_input_with_hidden_characters() {
        let mut c = SessionController::new();
        c.handle(Input::User(UserEvent::Hotkey));
        let id = c.session_id().unwrap();
        c.handle(Input::Session(id, SessionEvent::Transcript("q".into())));
        c.handle(Input::User(UserEvent::Hotkey));
        let request = ToolRequest {
            call_id: "1".into(),
            tool: "run_command".into(),
            arguments: "{}".into(),
            title: "Run command".into(),
            input: "ls\u{200B}\nrm x".into(),
            risk: Risk::External,
            needs_approval: true,
            reads_untrusted: true,
        };
        c.handle(Input::Session(
            id,
            SessionEvent::ModelToolRequests(vec![request]),
        ));
        let sheet = ViewModel::of(&c).sheet.unwrap();
        assert_eq!(sheet.body, "ls⟨U+200B⟩↵\nrm x");
        assert_eq!(sheet.format, Format::Exact);
        let labels: Vec<_> = sheet.buttons.iter().map(|b| b.label).collect();
        assert_eq!(labels, ["Reject", "Accept"]);
    }
}
