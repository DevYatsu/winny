//! The view model: what the UI shows, independent of how any OS draws it.
//!
//! The main loop builds a [`ViewModel`] and hands it to a [`Renderer`]. A
//! renderer draws only what the view model describes.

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

/// UI port. Each operating system provides one implementation.
pub trait Renderer {
    fn render(&mut self, view: &ViewModel);
}
