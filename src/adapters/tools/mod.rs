//! The tools winny offers to the model.

pub mod clipboard;
mod open_url;
pub mod selection;

use std::sync::Arc;

use crate::core::registry::Registry;
use selection::{Desktop, Selection};

/// A fresh set for one session: tools may keep state between their calls.
pub fn standard(desktop: Arc<dyn Desktop>) -> Registry {
    let text = Arc::new(clipboard::SystemClipboard);
    let selected = Selection::new(desktop, text.clone());
    Registry::default()
        .with(open_url::OpenUrl)
        .with(clipboard::GetClipboard(text.clone()))
        .with(clipboard::SetClipboard(text))
        .with(selection::GetSelection(selected.clone()))
        .with(selection::ReplaceSelection(selected))
}
