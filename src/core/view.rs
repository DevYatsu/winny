//! The view model: what the UI shows, independent of how any OS draws it.
//!
//! The main loop builds a [`ViewModel`] and hands it to a [`Renderer`]. A
//! renderer draws only what the view model describes.

use super::presentation::{Choice, Presentation, Tone, Width};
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
    /// Open a web address in the browser.
    Open(String),
    /// Speak this text out loud.
    Speak(String),
    /// Answer with exactly this.
    Say(String),
    Close,
    Accept(StepId),
    Reject(StepId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    /// Words, never only an icon.
    pub label: String,
    /// Read by screen readers.
    pub accessibility_label: String,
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
    pub tone: Tone,
    pub width: Width,
    /// Buttons placed under a code block of the body, by the block's index.
    pub code_buttons: Vec<(usize, Button)>,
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
        let reply = |listening: bool| {
            bubble(
                controller.message(),
                Format::Markdown,
                controller.look(),
                Shown {
                    listening,
                    can_reply: controller.can_reply(),
                },
            )
        };
        let sheet = match controller.state() {
            // The open microphone is said in words: the reply covers the HUD.
            State::FollowUp if !controller.message().is_empty() => Some(reply(true)),
            State::Answer => Some(reply(false)),
            State::Error => {
                let mut sheet = bubble(
                    controller.message(),
                    Format::Plain,
                    &Presentation::default(),
                    Shown::default(),
                );
                sheet.heading = "Something went wrong".into();
                Some(sheet)
            }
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
        tone: Tone::Neutral,
        width: Width::Regular,
        code_buttons: Vec::new(),
        buttons: vec![
            button(
                "Reject",
                "Reject this step and all that follow",
                UiAction::Reject(step.id),
            ),
            button(
                "Accept",
                "Accept and run this step",
                UiAction::Accept(step.id),
            ),
        ],
    }
}

fn button(label: &str, accessibility_label: &str, action: UiAction) -> Button {
    Button {
        label: label.into(),
        accessibility_label: accessibility_label.into(),
        action,
    }
}

/// What the conversation allows around a message.
#[derive(Clone, Copy, Default)]
struct Shown {
    listening: bool,
    can_reply: bool,
}

/// A message to read. Close is always last, whatever the model chose.
fn bubble(text: &str, format: Format, look: &Presentation, shown: Shown) -> Sheet {
    let default = [Choice::CopyReply];
    let mut footer = Vec::new();
    let mut code_buttons = Vec::new();
    for choice in look.buttons.as_deref().unwrap_or(&default) {
        match choice {
            Choice::CopyReply => footer.push(button(
                "Copy",
                "Copy this text",
                UiAction::Copy(text.into()),
            )),
            Choice::CopyCode { block, code } => code_buttons.push((
                *block,
                button("Copy code", "Copy this code", UiAction::Copy(code.clone())),
            )),
            Choice::CopyText { label, text } => footer.push(button(
                format!("Copy {label}").trim(),
                &format!("Copy {text}"),
                UiAction::Copy(text.clone()),
            )),
            Choice::OpenLink { url, host } => footer.push(button(
                &format!("Open {host}"),
                &format!("Open {url}"),
                UiAction::Open(url.clone()),
            )),
            Choice::Say(words) if shown.can_reply => footer.push(button(
                words,
                &format!("Answer: {words}"),
                UiAction::Say(words.clone()),
            )),
            Choice::Say(_) => {}
            Choice::Search { query, url } => footer.push(button(
                &format!("Search “{query}”"),
                &format!("Search the web for {query}"),
                UiAction::Open(url.clone()),
            )),
            Choice::ReadAloud => footer.push(button(
                "Read aloud",
                "Read this text aloud",
                UiAction::Speak(text.into()),
            )),
        }
    }
    footer.push(button("Close", "Close this message", UiAction::Close));
    let mark = match look.tone {
        Tone::Neutral => "",
        Tone::Success => "✓ ",
        Tone::Warning => "▲ ",
        Tone::Failure => "✕ ",
    };
    let title = look.title.as_deref().unwrap_or_default();
    // The open microphone is always said, whatever the model titled the reply.
    let heading = match (shown.listening, title) {
        (true, "") => "Listening… reply, or press Esc".to_owned(),
        (true, title) => format!("{mark}{title} · listening…"),
        (false, "") => mark.trim().to_owned(),
        (false, title) => format!("{mark}{title}"),
    };
    Sheet {
        heading,
        context: None,
        body: text.into(),
        format,
        tone: look.tone,
        width: look.width,
        code_buttons,
        buttons: footer,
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
            let labels: Vec<_> = sheet.buttons.iter().map(|b| b.label.as_str()).collect();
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
        let labels: Vec<_> = sheet.buttons.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, ["Reject", "Accept"]);
    }
}
