//! The view model: what the UI shows, independent of how any OS draws it.
//!
//! The main loop builds a [`ViewModel`] and hands it to a [`Renderer`]. A
//! renderer draws only what the view model describes.

use super::session::{SessionController, State};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    Speaker,
}

/// The small floating overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct Hud {
    pub icon: Icon,
    pub caption: Option<String>,
    /// Read by screen readers in place of the icon.
    pub accessibility_label: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewModel {
    pub hud: Option<Hud>,
}

impl ViewModel {
    /// Describes the current session. Idle shows nothing.
    pub fn of(controller: &SessionController) -> Self {
        let hud = (controller.state() != State::Idle).then(|| Hud {
            icon: Icon::Speaker,
            caption: None,
            accessibility_label: "winny is listening".into(),
        });
        Self { hud }
    }
}

/// UI port. Each operating system provides one implementation.
pub trait Renderer {
    fn render(&mut self, view: &ViewModel);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::session::{Input, UserEvent};

    #[test]
    fn the_hud_follows_the_session() {
        let mut c = SessionController::new();
        assert_eq!(ViewModel::of(&c), ViewModel::default());
        c.handle(Input::User(UserEvent::Hotkey));
        assert_eq!(ViewModel::of(&c).hud.map(|h| h.icon), Some(Icon::Speaker));
        c.handle(Input::User(UserEvent::Escape));
        assert_eq!(ViewModel::of(&c), ViewModel::default());
    }
}
