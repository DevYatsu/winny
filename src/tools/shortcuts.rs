//! Lists and runs user-defined Apple Shortcuts via `/usr/bin/shortcuts`.
//!
//! Listing runs without approval; executing a shortcut always requires user
//! approval because shortcuts can perform arbitrary local or external actions.

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

const SHORTCUTS_BIN: &str = "/usr/bin/shortcuts";
const TIMEOUT: Duration = Duration::from_secs(60);
const OUTPUT_CAP: usize = 4 * 1024;

/// Validates a shortcut name to prevent flag injection or empty invocations.
fn valid_name(name: &str) -> Result<&str, &'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("shortcut name must not be empty");
    }
    if trimmed.starts_with('-') {
        return Err("shortcut name must not start with '-'");
    }
    if trimmed.contains('\0') {
        return Err("shortcut name contains an invalid character");
    }
    Ok(trimmed)
}

/// Lists or runs user-defined Apple Shortcuts.
pub struct RunShortcut;

impl Tool for RunShortcut {
    fn name(&self) -> &'static str {
        "run_shortcut"
    }

    fn description(&self) -> &'static str {
        "List or run Apple Shortcuts (list first if exact name is unknown)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "run"]
                },
                "name": {
                    "type": "string",
                    "maxLength": 120,
                    "description": "Exact shortcut name (for run)"
                },
                "input": {
                    "type": "string",
                    "maxLength": 2000
                }
            },
            "required": ["action"]
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::External,
            permissions: &[],
            timeout: TIMEOUT,
            output_cap: OUTPUT_CAP,
            always_needs_approval: true,
            reads_untrusted: true,
        }
    }

    fn needs_approval(&self, arguments: &Value) -> bool {
        arguments["action"].as_str() != Some("list")
    }

    fn preview(&self, arguments: &Value) -> Preview {
        match arguments["action"].as_str() {
            Some("list") => Preview {
                title: "List shortcuts".into(),
                input: String::new(),
            },
            _ => {
                let name = arguments["name"].as_str().unwrap_or_default();
                let input = arguments["input"].as_str().unwrap_or_default().trim();
                Preview {
                    title: "Run shortcut".into(),
                    input: if input.is_empty() {
                        name.into()
                    } else {
                        format!("{name}\n{input}")
                    },
                }
            }
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            match arguments["action"].as_str().unwrap_or_default() {
                "list" => match Command::new(SHORTCUTS_BIN)
                    .arg("list")
                    .stdin(Stdio::null())
                    .kill_on_drop(true)
                    .output()
                    .await
                {
                    Ok(out) if out.status.success() => {
                        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                        if text.is_empty() {
                            ToolResult::ok("No shortcuts are installed.")
                        } else {
                            ToolResult::ok(text)
                        }
                    }
                    Ok(out) => ToolResult::error(
                        "shortcuts_failed",
                        String::from_utf8_lossy(&out.stderr).trim().to_owned(),
                    ),
                    Err(e) => ToolResult::error("shortcuts_failed", e.to_string()),
                },
                "run" => {
                    let raw_name = arguments["name"].as_str().unwrap_or_default();
                    let name = match valid_name(raw_name) {
                        Ok(n) => n,
                        Err(msg) => return ToolResult::error("invalid_arguments", msg),
                    };
                    let input = arguments["input"].as_str();

                    let mut cmd = Command::new(SHORTCUTS_BIN);
                    cmd.args(["run", name])
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .kill_on_drop(true);
                    if input.is_some() {
                        cmd.stdin(Stdio::piped());
                    } else {
                        cmd.stdin(Stdio::null());
                    }

                    let mut child = match cmd.spawn() {
                        Ok(c) => c,
                        Err(e) => return ToolResult::error("shortcuts_failed", e.to_string()),
                    };

                    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
                        let _ = stdin.write_all(text.as_bytes()).await;
                        let _ = stdin.shutdown().await;
                    }

                    match child.wait_with_output().await {
                        Ok(out) if out.status.success() => {
                            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                            if stdout.is_empty() {
                                ToolResult::ok(format!("Ran shortcut “{name}”."))
                            } else {
                                ToolResult::ok(stdout)
                            }
                        }
                        Ok(out) => {
                            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                            ToolResult::error(
                                "shortcut_failed",
                                if stderr.is_empty() {
                                    format!("Shortcut “{name}” exited with {}.", out.status)
                                } else {
                                    stderr
                                },
                            )
                        }
                        Err(e) => ToolResult::error("shortcut_failed", e.to_string()),
                    }
                }
                _ => ToolResult::error("invalid_arguments", "unknown action"),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema;

    #[test]
    fn list_runs_without_approval_and_run_requires_approval() {
        let d = RunShortcut.declaration();
        assert_eq!(d.risk, Risk::External);
        assert!(d.always_needs_approval);
        assert!(d.reads_untrusted);
        assert!(!RunShortcut.needs_approval(&json!({"action": "list"})));
        assert!(RunShortcut.needs_approval(&json!({"action": "run", "name": "Morning Routine"})));
    }

    #[test]
    fn rejects_flag_like_or_empty_shortcut_names() {
        assert_eq!(valid_name("  Morning Routine  "), Ok("Morning Routine"));
        assert!(valid_name("").is_err());
        assert!(valid_name("   ").is_err());
        assert!(valid_name("--help").is_err());
        assert!(valid_name("-i").is_err());
    }

    #[test]
    fn schema_validates_shortcut_actions() {
        let s = RunShortcut.parameters_schema();
        assert!(schema::validate(&s, &json!({"action": "list"})).is_ok());
        assert!(
            schema::validate(
                &s,
                &json!({"action": "run", "name": "Backup", "input": "now"})
            )
            .is_ok()
        );
        assert!(schema::validate(&s, &json!({"action": "delete"})).is_err());
    }
}
