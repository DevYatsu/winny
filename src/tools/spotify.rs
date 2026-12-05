//! Spotify playback through fixed AppleScript commands.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

use super::{Declaration, Permission, Preview, Risk, Tool, ToolResult};
use crate::listen::audio;
use crate::llm::BoxFuture;

/// Each action and the only script it can run. The model picks a name and
/// never supplies script text.
const ACTIONS: [(&str, &str); 4] = [
    ("play", r#"tell application "Spotify" to play"#),
    ("pause", r#"tell application "Spotify" to pause"#),
    ("next", r#"tell application "Spotify" to next track"#),
    (
        "previous",
        r#"tell application "Spotify" to previous track"#,
    ),
];

/// AppleScript's code for a refused Automation permission.
const NOT_AUTHORIZED: &str = "-1743";

pub struct SpotifyControl;

fn script(action: &str) -> Option<&'static str> {
    ACTIONS
        .iter()
        .find(|(name, _)| *name == action)
        .map(|(_, script)| *script)
}

fn failure(stderr: &str) -> ToolResult {
    if stderr.contains(NOT_AUTHORIZED) {
        ToolResult::error(
            "automation_denied",
            "winny may not control Spotify. Tell the user to allow it in System Settings, \
             Privacy & Security, Automation.",
        )
    } else {
        ToolResult::error("spotify_failed", stderr.trim())
    }
}

async fn succeeds(program: &str, arguments: &[&str]) -> std::io::Result<std::process::Output> {
    Command::new(program)
        .args(arguments)
        .kill_on_drop(true)
        .output()
        .await
}

impl Tool for SpotifyControl {
    fn name(&self) -> &'static str {
        "spotify_control"
    }

    fn description(&self) -> &'static str {
        "Control Spotify playback."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"action": {
                "type": "string",
                "enum": ACTIONS.map(|(name, _)| name),
            }},
            "required": ["action"],
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Write,
            permissions: &[Permission::Automation],
            // Long enough to answer the first permission prompt.
            timeout: Duration::from_secs(30),
            output_cap: 1024,
            always_needs_approval: false,
            reads_untrusted: false,
        }
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let action = arguments["action"].as_str().unwrap_or_default();
        Preview {
            title: format!("Spotify: {action}"),
            input: script(action).unwrap_or_default().into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let Some(script) = arguments["action"].as_str().and_then(script) else {
                return ToolResult::error("invalid_arguments", "unknown action");
            };
            // The user now decides what plays: winny's own pause is undone by them.
            audio::forget_players();
            // Naming a missing app in a script opens a "Where is it?" dialog.
            // `open -R` only looks the app up.
            match succeeds("/usr/bin/open", &["-Ra", "Spotify"]).await {
                Ok(out) if out.status.success() => {}
                _ => return ToolResult::error("spotify_missing", "Spotify is not installed"),
            }
            match succeeds("/usr/bin/osascript", &["-e", script]).await {
                Ok(out) if out.status.success() => ToolResult::ok("Done."),
                Ok(out) => failure(&String::from_utf8_lossy(&out.stderr)),
                Err(e) => ToolResult::error("spotify_failed", e.to_string()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema;

    #[test]
    fn only_enumerated_actions_pass_the_schema() {
        let schema = SpotifyControl.parameters_schema();
        assert!(schema::validate(&schema, &json!({"action": "next"})).is_ok());
        assert!(schema::validate(&schema, &json!({"action": "quit"})).is_err());
        assert_eq!(SpotifyControl.declaration().risk, Risk::Write);
    }

    #[test]
    fn a_denied_permission_is_recognized() {
        let result = failure("execution error: Not authorized to send Apple events (-1743)");
        assert_eq!(result.code, Some("automation_denied"));
    }
}
