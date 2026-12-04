//! The tools winny offers to the model.

mod open_url;

use crate::core::registry::Registry;

pub fn standard() -> Registry {
    Registry::default().with(open_url::OpenUrl)
}
