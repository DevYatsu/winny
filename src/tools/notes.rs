//! Apple Notes integration via fixed `on run argv` AppleScripts.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

use super::{Declaration, Permission, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

const NOT_AUTHORIZED: &str = "-1743";

const LIST_SCRIPT: &str = r#"on run argv
    set maxCount to (item 1 of argv) as integer
    set outLines to {}
    tell application "Notes"
        set allNotes to every note
        set n to count of allNotes
        if n > maxCount then set n to maxCount
        repeat with i from 1 to n
            set end of outLines to ("- " & (name of item i of allNotes))
        end repeat
    end tell
    set AppleScript's text item delimiters to linefeed
    return outLines as text
end run"#;

const SEARCH_SCRIPT: &str = r#"on run argv
    set q to item 1 of argv
    set outLines to {}
    tell application "Notes"
        set matches to (every note whose name contains q or plaintext contains q)
        set n to count of matches
        if n > 15 then set n to 15
        repeat with i from 1 to n
            set end of outLines to ("- " & (name of item i of matches))
        end repeat
    end tell
    set AppleScript's text item delimiters to linefeed
    return outLines as text
end run"#;

const READ_SCRIPT: &str = r#"on run argv
    set wanted to item 1 of argv
    tell application "Notes"
        set matches to (every note whose name is wanted)
        if (count of matches) is 0 then
            set matches to (every note whose name contains wanted)
        end if
        if (count of matches) is 0 then
            return ""
        end if
        return plaintext of (item 1 of matches)
    end tell
end run"#;

const CREATE_SCRIPT: &str = r#"on run argv
    set noteTitle to item 1 of argv
    set noteBody to item 2 of argv
    tell application "Notes"
        make new note with properties {name:noteTitle, body:noteBody}
    end tell
    return noteTitle
end run"#;

const APPEND_SCRIPT: &str = r#"on run argv
    set wanted to item 1 of argv
    set extraHtml to item 2 of argv
    tell application "Notes"
        set matches to (every note whose name is wanted)
        if (count of matches) is 0 then
            return ""
        end if
        set target to item 1 of matches
        set body of target to (body of target) & extraHtml
        return name of target
    end tell
end run"#;

/// Escapes plain text into minimal safe HTML for Apple Notes' `body` property.
fn text_to_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push_str("<br>");
        }
        for ch in line.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                other => out.push(other),
            }
        }
    }
    out
}

async fn run_osascript(script: &str, args: &[&str]) -> Result<String, ToolResult> {
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", script, "--"])
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| ToolResult::error("notes_failed", e.to_string()))?;

    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains(NOT_AUTHORIZED) {
            Err(ToolResult::error(
                "automation_denied",
                "winny may not access Notes. Tell the user to allow it in System Settings, \
                 Privacy & Security, Automation.",
            ))
        } else {
            Err(ToolResult::error("notes_failed", stderr.trim().to_owned()))
        }
    }
}

/// Lists, searches, reads, creates, and appends to Apple Notes.
pub struct Notes;

impl Tool for Notes {
    fn name(&self) -> &'static str {
        "notes"
    }

    fn description(&self) -> &'static str {
        "Work with Apple Notes: list recent notes (\"list\"), search by keyword (\"search\"), \
         read a note's text (\"read\"), create a new note (\"create\"), or append text to an \
         existing note (\"append\")."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "search", "read", "create", "append"]
                },
                "title": {
                    "type": "string",
                    "maxLength": 160,
                    "description": "Note title (for read, create, append)"
                },
                "query": {
                    "type": "string",
                    "maxLength": 120,
                    "description": "Search keyword (for search)"
                },
                "body": {
                    "type": "string",
                    "maxLength": 2000,
                    "description": "Plain text content (for create or append)"
                }
            },
            "required": ["action"]
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Write,
            permissions: &[Permission::Automation],
            timeout: Duration::from_secs(30),
            output_cap: 4096,
            always_needs_approval: false,
            reads_untrusted: true,
        }
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let action = arguments["action"].as_str().unwrap_or_default();
        let title = arguments["title"].as_str().unwrap_or_default();
        let query = arguments["query"].as_str().unwrap_or_default();
        let body = arguments["body"].as_str().unwrap_or_default();
        let input = match action {
            "create" | "append" if !body.is_empty() => format!("{title}\n{body}"),
            "search" => query.into(),
            _ => title.into(),
        };
        Preview {
            title: format!("Notes: {action}"),
            input,
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            match arguments["action"].as_str().unwrap_or_default() {
                "list" => match run_osascript(LIST_SCRIPT, &["20"]).await {
                    Ok(out) if out.is_empty() => ToolResult::ok("No notes found."),
                    Ok(out) => ToolResult::ok(out),
                    Err(err) => err,
                },
                "search" => {
                    let query = arguments["query"].as_str().unwrap_or_default().trim();
                    if query.is_empty() {
                        return ToolResult::error("invalid_arguments", "query is required");
                    }
                    match run_osascript(SEARCH_SCRIPT, &[query]).await {
                        Ok(out) if out.is_empty() => {
                            ToolResult::ok(format!("No notes matched “{query}”."))
                        }
                        Ok(out) => ToolResult::ok(out),
                        Err(err) => err,
                    }
                }
                "read" => {
                    let title = arguments["title"].as_str().unwrap_or_default().trim();
                    if title.is_empty() {
                        return ToolResult::error("invalid_arguments", "title is required");
                    }
                    match run_osascript(READ_SCRIPT, &[title]).await {
                        Ok(out) if out.is_empty() => ToolResult::error(
                            "note_not_found",
                            format!("No note matched “{title}”."),
                        ),
                        Ok(out) => ToolResult::ok(out),
                        Err(err) => err,
                    }
                }
                "create" => {
                    let title = arguments["title"].as_str().unwrap_or_default().trim();
                    if title.is_empty() {
                        return ToolResult::error("invalid_arguments", "title is required");
                    }
                    let body = arguments["body"].as_str().unwrap_or_default().trim();
                    let html = format!(
                        "<h1>{}</h1><div>{}</div>",
                        text_to_html(title),
                        text_to_html(body)
                    );
                    match run_osascript(CREATE_SCRIPT, &[title, &html]).await {
                        Ok(_) => ToolResult::ok(format!("Created note “{title}”.")),
                        Err(err) => err,
                    }
                }
                "append" => {
                    let title = arguments["title"].as_str().unwrap_or_default().trim();
                    let body = arguments["body"].as_str().unwrap_or_default().trim();
                    if title.is_empty() || body.is_empty() {
                        return ToolResult::error(
                            "invalid_arguments",
                            "title and body are required for append",
                        );
                    }
                    let html = format!("<div><br>{}</div>", text_to_html(body));
                    match run_osascript(APPEND_SCRIPT, &[title, &html]).await {
                        Ok(name) if !name.is_empty() => {
                            ToolResult::ok(format!("Appended to note “{name}”."))
                        }
                        Ok(_) => ToolResult::error(
                            "note_not_found",
                            format!("No note named “{title}” was found."),
                        ),
                        Err(err) => err,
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
    fn escapes_html_and_preserves_line_breaks() {
        assert_eq!(
            text_to_html("a < b & c\nline 2"),
            "a &lt; b &amp; c<br>line 2"
        );
    }

    #[test]
    fn schema_validates_notes_actions() {
        let s = Notes.parameters_schema();
        assert!(schema::validate(&s, &json!({"action": "list"})).is_ok());
        assert!(schema::validate(&s, &json!({"action": "search", "query": "tax"})).is_ok());
        assert!(
            schema::validate(
                &s,
                &json!({"action": "append", "title": "Groceries", "body": "Milk"})
            )
            .is_ok()
        );
        assert!(schema::validate(&s, &json!({"action": "delete"})).is_err());
    }
}
