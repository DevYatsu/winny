//! All tools winny offers to the model, their contract, validation, and registration.

pub mod clipboard;
#[cfg(target_os = "macos")]
pub mod computer;
#[cfg(target_os = "macos")]
pub mod context;
#[cfg(target_os = "macos")]
pub mod desktop;
#[cfg(target_os = "macos")]
pub mod device;
pub mod dictate;
pub mod mcp;
pub mod memory;
#[cfg(target_os = "macos")]
pub mod notes;
mod open_url;
#[cfg(target_os = "macos")]
pub mod pim;
pub mod registry;
pub mod reveal;
pub mod schema;
#[cfg(target_os = "macos")]
pub mod screen;
#[cfg(target_os = "macos")]
pub mod search_files;
pub mod selection;
#[cfg(target_os = "macos")]
pub mod settings;
#[cfg(target_os = "macos")]
pub mod shell;
pub mod shell_allowlist;
#[cfg(target_os = "macos")]
pub mod shortcuts;
#[cfg(target_os = "macos")]
pub mod spotify;
#[cfg(target_os = "macos")]
pub mod stats;
#[cfg(target_os = "macos")]
pub mod timer;
pub mod untrusted;
pub mod web;
#[cfg(target_os = "macos")]
pub mod window_mgmt;
pub mod windows;

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::llm::BoxFuture;
use registry::Registry;
use selection::{Desktop, Selection};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Error,
    Rejected,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolResult {
    pub status: Status,
    pub content: String,
    /// Set exactly when `status` is `error`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Optional image attachment forwarded to multimodal providers alongside
    /// the serialized tool result text.
    #[serde(skip)]
    pub image: Option<crate::llm::ImageAttachment>,
}

impl ToolResult {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            status: Status::Ok,
            content: content.into(),
            code: None,
            message: None,
            image: None,
        }
    }

    pub fn ok_with_image(
        content: impl Into<String>,
        media_type: &'static str,
        base64: String,
    ) -> Self {
        Self {
            status: Status::Ok,
            content: content.into(),
            code: None,
            message: None,
            image: Some(crate::llm::ImageAttachment { media_type, base64 }),
        }
    }

    pub fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: Status::Error,
            content: String::new(),
            code: Some(code),
            message: Some(message.into()),
            image: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Read,
    Write,
    /// Reaches outside the device.
    External,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Risk::Read => "read",
            Risk::Write => "write",
            Risk::External => "external",
        }
    }
}

/// Operating system permissions a tool depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Accessibility,
    Automation,
}

#[derive(Clone, Copy, Debug)]
pub struct Declaration {
    pub risk: Risk,
    pub permissions: &'static [Permission],
    pub timeout: Duration,
    /// Largest content, in bytes, returned to the model.
    pub output_cap: usize,
    pub always_needs_approval: bool,
    /// The result carries text an attacker could have written, which could
    /// hold instructions for the model (prompt injection).
    pub reads_untrusted: bool,
}

/// What the user sees about one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub title: String,
    /// The exact input, never a summary.
    pub input: String,
}

pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    /// JSON Schema of the arguments, within the subset in [`schema`].
    fn parameters_schema(&self) -> Value;
    fn declaration(&self) -> Declaration;
    /// Whether this specific call requires user approval before running.
    fn needs_approval(&self, _arguments: &Value) -> bool {
        self.declaration().always_needs_approval
    }
    /// Whether a successful call completes a one-shot command on its own,
    /// ending directly with the Done checkmark instead of asking the model
    /// for a confirmation reply.
    fn finishes_silently(&self, _arguments: &Value) -> bool {
        false
    }
    /// Called only with arguments that match the schema.
    fn preview(&self, arguments: &Value) -> Preview;
    /// Called only with arguments that match the schema. Dropping the future
    /// must cancel the work.
    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult>;
}

/// Portable tools for one session: tools may keep state between their calls.
pub fn standard(desktop: Arc<dyn Desktop>) -> Registry {
    let text = Arc::new(clipboard::SystemClipboard);
    let selected = Selection::new(desktop.clone(), text.clone());
    Registry::default()
        .with(open_url::OpenUrl)
        .with(clipboard::GetClipboard(text.clone()))
        .with(clipboard::SetClipboard(text.clone()))
        .with(selection::GetSelection(selected.clone()))
        .with(selection::ReplaceSelection(selected))
        .with(dictate::TypeText::new(desktop, text))
}

/// Full macOS toolset for one session.
#[cfg(target_os = "macos")]
pub fn build() -> Registry {
    standard(Arc::new(desktop::MacDesktop))
        .with(spotify::SpotifyControl)
        .with(shell::RunCommand)
        .with(settings::OpenSettings)
        .with(stats::OpenStats)
        .with(computer::OpenApp)
        .with(computer::OpenPath)
        .with(computer::QuitApp)
        .with(computer::MediaControl)
        .with(computer::Volume)
        .with(computer::SystemAction)
        .with(window_mgmt::ManageWindow)
        .with(device::DeviceControl)
        .with(context::GetActiveContext)
        .with(timer::SetTimer)
        .with(shortcuts::RunShortcut)
        .with(pim::Calendar)
        .with(pim::Reminders)
        .with(notes::Notes)
        .with(search_files::SearchFiles)
        .with(web::WebSearch)
        .with(web::FetchUrl)
        .with(memory::Memory)
        .with(screen::CaptureScreen)
        .with(mcp::Mcp)
        .with(windows::webview::ListWindows)
        .with(windows::webview::ReadWindow)
        .with(windows::webview::WriteWindow)
        .with(windows::webview::EditWindow)
        .with(windows::webview::RevertWindow)
        .with(windows::webview::ShowWindow)
        .with(windows::webview::DeleteWindow)
}
