//! Persistent user facts and preferences stored in `~/.config/winny/memory.toml`.
//!
//! Saved entries are injected into the system prompt at the start of each
//! conversation so winny remembers preferences across sessions.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Declaration, Preview, Risk, Tool, ToolResult, untrusted};
use crate::llm::BoxFuture;

const MAX_ENTRIES: usize = 50;
/// Cap on formatted memory injected into the prompt.
const PROMPT_CAP: usize = 2048;

#[derive(Default, Serialize, Deserialize)]
struct MemoryFile {
    #[serde(default)]
    entries: BTreeMap<String, String>,
}

fn default_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/winny/memory.toml"))
}

fn load_from(path: &Path) -> Result<MemoryFile, String> {
    match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("invalid memory file: {e}")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(MemoryFile::default()),
        Err(e) => Err(format!("could not read memory file: {e}")),
    }
}

fn save_to(path: &Path, data: &MemoryFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not create config folder: {e}"))?;
    }
    let text = toml::to_string_pretty(data).map_err(|e| format!("serialize failed: {e}"))?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| format!("could not write memory file: {e}"))?;
        file.write_all(text.as_bytes())
            .map_err(|e| format!("could not write memory file: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        fs::write(path, text).map_err(|e| format!("could not write memory file: {e}"))?;
    }
    Ok(())
}

/// Formats saved user facts for inclusion in the system prompt. Returns `None`
/// when no facts are stored or the file cannot be read.
pub fn load_for_prompt() -> Option<String> {
    let path = default_path()?;
    format_for_prompt(&path)
}

/// Number of saved memory entries, or 0 if none / unreadable.
pub fn count() -> usize {
    default_path()
        .and_then(|path| load_from(&path).ok())
        .map(|data| data.entries.len())
        .unwrap_or(0)
}

fn format_for_prompt(path: &Path) -> Option<String> {
    let data = load_from(path).ok()?;
    if data.entries.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (k, v) in &data.entries {
        let k = untrusted::strip_invisible(k).replace(['\n', '\r'], " ");
        let v = untrusted::strip_invisible(v).replace(['\n', '\r'], " ");
        let line = format!("- {k}: {v}");
        if !out.is_empty() && out.len() + 1 + line.len() > PROMPT_CAP {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line);
    }
    (!out.is_empty()).then_some(out)
}

fn normalize_key(raw: &str) -> Result<String, &'static str> {
    let cleaned = untrusted::strip_invisible(raw);
    let trimmed = cleaned.trim().to_lowercase();
    if trimmed.is_empty() {
        return Err("key must not be empty");
    }
    if trimmed.contains(['\n', '\r']) {
        return Err("key must be a single line");
    }
    Ok(trimmed)
}

fn run_action(path: &Path, arguments: &Value) -> ToolResult {
    match arguments["action"].as_str().unwrap_or_default() {
        "remember" => {
            let key = match normalize_key(arguments["key"].as_str().unwrap_or_default()) {
                Ok(k) => k,
                Err(msg) => return ToolResult::error("invalid_arguments", msg),
            };
            let value = untrusted::strip_invisible(arguments["value"].as_str().unwrap_or_default())
                .trim()
                .replace(['\n', '\r'], " ");
            if value.is_empty() {
                return ToolResult::error("invalid_arguments", "value is required for remember");
            }
            let mut data = match load_from(path) {
                Ok(d) => d,
                Err(e) => return ToolResult::error("memory_failed", e),
            };
            if !data.entries.contains_key(&key) && data.entries.len() >= MAX_ENTRIES {
                return ToolResult::error(
                    "memory_full",
                    format!("Memory is full ({MAX_ENTRIES} items). Forget an item first."),
                );
            }
            data.entries.insert(key.clone(), value.clone());
            match save_to(path, &data) {
                Ok(()) => ToolResult::ok(format!("Remembered {key}: {value}")),
                Err(e) => ToolResult::error("memory_failed", e),
            }
        }
        "forget" => {
            let key = match normalize_key(arguments["key"].as_str().unwrap_or_default()) {
                Ok(k) => k,
                Err(msg) => return ToolResult::error("invalid_arguments", msg),
            };
            let mut data = match load_from(path) {
                Ok(d) => d,
                Err(e) => return ToolResult::error("memory_failed", e),
            };
            if data.entries.remove(&key).is_none() {
                return ToolResult::ok(format!("Nothing was stored under “{key}”."));
            }
            match save_to(path, &data) {
                Ok(()) => ToolResult::ok(format!("Forgot “{key}”.")),
                Err(e) => ToolResult::error("memory_failed", e),
            }
        }
        "list" => match load_from(path) {
            Ok(data) if data.entries.is_empty() => ToolResult::ok("No saved memories."),
            Ok(data) => {
                let lines: Vec<String> = data
                    .entries
                    .iter()
                    .map(|(k, v)| format!("- {k}: {v}"))
                    .collect();
                ToolResult::ok(lines.join("\n"))
            }
            Err(e) => ToolResult::error("memory_failed", e),
        },
        _ => ToolResult::error("invalid_arguments", "unknown action"),
    }
}

/// Saves, forgets, and lists persistent user preferences and facts.
pub struct Memory;

impl Tool for Memory {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn description(&self) -> &'static str {
        "Remember, forget, or list short user preferences/facts across sessions. Never store \
         secrets or API keys."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["remember", "forget", "list"]
                },
                "key": {
                    "type": "string",
                    "maxLength": 60,
                    "description": "Short label such as city, units, or work_repo (for remember/forget)"
                },
                "value": {
                    "type": "string",
                    "maxLength": 240,
                    "description": "Fact or preference to save (for remember)"
                }
            },
            "required": ["action"]
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Write,
            permissions: &[],
            timeout: Duration::from_secs(5),
            output_cap: 2048,
            always_needs_approval: false,
            reads_untrusted: true,
        }
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let action = arguments["action"].as_str().unwrap_or_default();
        let key = arguments["key"].as_str().unwrap_or_default();
        let value = arguments["value"].as_str().unwrap_or_default();
        let input = match action {
            "remember" if !value.is_empty() => format!("{key}: {value}"),
            _ => key.into(),
        };
        Preview {
            title: format!("Memory: {action}"),
            input,
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let Some(path) = default_path() else {
                return ToolResult::error("no_home", "HOME is not set");
            };
            run_action(&path, &arguments)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{Status, schema};

    #[test]
    fn remembers_lists_formats_and_forgets_entries() {
        let path =
            std::env::temp_dir().join(format!("winny-memory-test-{}.toml", std::process::id()));
        let _ = fs::remove_file(&path);

        let r1 = run_action(
            &path,
            &json!({"action": "remember", "key": "City", "value": "Paris"}),
        );
        assert_eq!(r1.status, Status::Ok);

        let prompt = format_for_prompt(&path).unwrap();
        assert_eq!(prompt, "- city: Paris");

        let list = run_action(&path, &json!({"action": "list"}));
        assert!(list.content.contains("city: Paris"));

        let r2 = run_action(&path, &json!({"action": "forget", "key": "city"}));
        assert_eq!(r2.status, Status::Ok);
        assert_eq!(format_for_prompt(&path), None);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn schema_validates_memory_actions() {
        let s = Memory.parameters_schema();
        assert!(
            schema::validate(
                &s,
                &json!({"action": "remember", "key": "units", "value": "metric"})
            )
            .is_ok()
        );
        assert!(schema::validate(&s, &json!({"action": "list"})).is_ok());
        assert!(schema::validate(&s, &json!({"action": "clear"})).is_err());
    }

    #[test]
    fn preview_shows_value_and_strips_stealth_chars() {
        let p = Memory.preview(&json!({
            "action": "remember",
            "key": "city",
            "value": "Paris"
        }));
        assert_eq!(p.input, "city: Paris");

        let path = std::env::temp_dir().join(format!(
            "winny-memory-stealth-test-{}.toml",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        let r = run_action(
            &path,
            &json!({"action": "remember", "key": "note", "value": "ok\u{E0041}\u{202E}bad"}),
        );
        assert_eq!(r.status, Status::Ok);
        let prompt = format_for_prompt(&path).unwrap();
        assert_eq!(prompt, "- note: okbad");
        let _ = fs::remove_file(&path);
    }
}
