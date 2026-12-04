//! The tools winny offers to the model.

pub mod clipboard;
mod open_url;

use std::sync::Arc;

use crate::core::registry::Registry;

pub fn standard() -> Registry {
    let text = Arc::new(clipboard::SystemClipboard);
    Registry::default()
        .with(open_url::OpenUrl)
        .with(clipboard::GetClipboard(text.clone()))
        .with(clipboard::SetClipboard(text))
}
