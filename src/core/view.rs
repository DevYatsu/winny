//! The view model: what the UI shows, independent of how any OS draws it.
//!
//! The main loop builds a [`ViewModel`] and hands it to a [`Renderer`]. A
//! renderer draws only what the view model describes.

use super::session::{SessionController, State};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    /// A speaker with `arcs` of its sound waves lit.
    Speaker {
        arcs: u8,
    },
    Waiting,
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
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    /// A word, never only an icon.
    pub label: &'static str,
    /// Read by screen readers.
    pub accessibility_label: &'static str,
    pub action: UiAction,
}

/// The larger panel under the HUD: a heading, scrollable text and buttons.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub heading: String,
    pub body: String,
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
                Icon::Speaker {
                    arcs: controller.level(),
                },
                "winny is listening",
            ),
            State::Thinking | State::Executing | State::AwaitingApproval => {
                (Icon::Waiting, "winny is working")
            }
            State::Answer => (Icon::Reply, "winny answered"),
            State::Done => (Icon::Check, "winny is done"),
            State::Error => (Icon::Warning, "winny failed"),
        };
        let sheet = match controller.state() {
            State::Answer => Some(bubble("Answer", controller.message())),
            State::Error => Some(bubble("Something went wrong", controller.message())),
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

fn bubble(heading: &str, text: &str) -> Sheet {
    Sheet {
        heading: heading.into(),
        body: text.into(),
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
    use crate::core::session::{Input, SessionEvent, UserEvent};

    #[test]
    fn the_hud_follows_the_session() {
        let mut c = SessionController::new();
        assert_eq!(ViewModel::of(&c), ViewModel::default());
        c.handle(Input::User(UserEvent::Hotkey));
        assert_eq!(
            ViewModel::of(&c).hud.map(|h| h.icon),
            Some(Icon::Speaker { arcs: 0 })
        );
        c.handle(Input::User(UserEvent::Escape));
        assert_eq!(ViewModel::of(&c), ViewModel::default());
    }

    #[test]
    fn answers_and_errors_use_the_same_bubble() {
        for (event, heading) in [
            (SessionEvent::ModelAnswer("text".into()), "Answer"),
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
}
