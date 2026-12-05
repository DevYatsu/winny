//! Countdown timers that persist across sessions and fire native macOS
//! notifications with sound when time is up.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::process::Command;
use tokio::task::JoinHandle;

use super::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

/// Maximum timer duration: 24 hours.
const MAX_SECONDS: u64 = 24 * 60 * 60;

/// Static AppleScript that receives message and title via `argv` so untrusted
/// text is never interpolated into script syntax.
const NOTIFY_SCRIPT: &str = r#"on run argv
    display notification (item 1 of argv) with title (item 2 of argv) sound name "Glass"
end run"#;

struct ActiveTimer {
    id: u64,
    label: String,
    ends_at: Instant,
    handle: JoinHandle<()>,
}

#[derive(Default)]
struct TimerStore {
    next_id: u64,
    timers: Vec<ActiveTimer>,
}

fn store() -> &'static Mutex<TimerStore> {
    static STORE: OnceLock<Mutex<TimerStore>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(TimerStore::default()))
}

fn format_duration(seconds: u64) -> String {
    let h = seconds / 3600;
    let m = (seconds % 3600) / 60;
    let s = seconds % 60;
    match (h, m, s) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, 0, 0) => format!("{h}h"),
        (h, m, 0) => format!("{h}h {m}m"),
        (h, m, s) => format!("{h}h {m}m {s}s"),
    }
}

async fn send_notification(title: &str, message: &str) {
    let _ = Command::new("/usr/bin/osascript")
        .args(["-e", NOTIFY_SCRIPT, "--", message, title])
        .kill_on_drop(true)
        .output()
        .await;
}

fn start_timer(seconds: u64, label: String, notify: bool) -> (u64, String) {
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    guard.next_id += 1;
    let id = guard.next_id;
    let display_label = if label.is_empty() {
        format!("Timer #{id}")
    } else {
        label
    };
    let ends_at = Instant::now() + Duration::from_secs(seconds);
    let task_label = display_label.clone();

    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
        {
            let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
            guard.timers.retain(|t| t.id != id);
        }
        if notify {
            send_notification("winny", &format!("{task_label} is done.")).await;
        }
    });

    guard.timers.push(ActiveTimer {
        id,
        label: display_label.clone(),
        ends_at,
        handle,
    });
    (id, display_label)
}

fn list_timers() -> Vec<(u64, String, u64)> {
    let now = Instant::now();
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    guard.timers.retain(|t| t.ends_at > now);
    guard
        .timers
        .iter()
        .map(|t| {
            let remaining = t.ends_at.saturating_duration_since(now).as_secs().max(1);
            (t.id, t.label.clone(), remaining)
        })
        .collect()
}

fn cancel_timers(id: Option<u64>, label: Option<&str>) -> Vec<String> {
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    let mut cancelled = Vec::new();
    let label_lower = label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let mut kept = Vec::with_capacity(guard.timers.len());
    for timer in guard.timers.drain(..) {
        let matches = match (id, &label_lower) {
            (Some(target_id), _) => timer.id == target_id,
            (None, Some(wanted)) => timer.label.to_lowercase().contains(wanted),
            (None, None) => true,
        };
        if matches {
            timer.handle.abort();
            cancelled.push(timer.label);
        } else {
            kept.push(timer);
        }
    }
    guard.timers = kept;
    cancelled
}

/// Starts, lists, and cancels background countdown timers.
pub struct SetTimer;

impl Tool for SetTimer {
    fn name(&self) -> &'static str {
        "set_timer"
    }

    fn description(&self) -> &'static str {
        "Start, list, or cancel background countdown timers (macOS notification + sound on \
         completion). For visible timer apps, use write_window."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["start", "list", "cancel"]
                },
                "seconds": {
                    "type": "integer",
                    "description": "Duration in seconds (1 to 86400), required for start"
                },
                "label": {
                    "type": "string",
                    "maxLength": 80,
                    "description": "Short label for the timer (optional for start or cancel)"
                },
                "id": {
                    "type": "integer",
                    "description": "Timer ID to cancel (optional for cancel)"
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
            output_cap: 1024,
            always_needs_approval: false,
            reads_untrusted: true,
        }
    }

    fn finishes_silently(&self, arguments: &Value) -> bool {
        arguments["action"].as_str() == Some("start")
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let action = arguments["action"].as_str().unwrap_or_default();
        let input = match action {
            "start" => {
                let dur = arguments["seconds"]
                    .as_u64()
                    .map(format_duration)
                    .unwrap_or_default();
                let label = arguments["label"].as_str().unwrap_or_default().trim();
                if label.is_empty() {
                    dur
                } else {
                    format!("{dur} — {label}")
                }
            }
            "cancel" => arguments["label"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| arguments["id"].as_u64().map(|id| format!("#{id}")))
                .unwrap_or_else(|| "all".into()),
            _ => String::new(),
        };
        Preview {
            title: format!("Timer: {action}"),
            input,
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            match arguments["action"].as_str().unwrap_or_default() {
                "start" => {
                    let Some(seconds) = arguments["seconds"].as_u64() else {
                        return ToolResult::error(
                            "invalid_arguments",
                            "seconds must be a positive integer for start",
                        );
                    };
                    if seconds == 0 || seconds > MAX_SECONDS {
                        return ToolResult::error(
                            "invalid_arguments",
                            format!("seconds must be between 1 and {MAX_SECONDS}"),
                        );
                    }
                    let label = arguments["label"]
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_owned();
                    let (id, name) = start_timer(seconds, label, true);
                    ToolResult::ok(format!(
                        "Started {name} (#{id}) for {}.",
                        format_duration(seconds)
                    ))
                }
                "list" => {
                    let active = list_timers();
                    if active.is_empty() {
                        return ToolResult::ok("No active timers.");
                    }
                    let lines: Vec<String> = active
                        .into_iter()
                        .map(|(id, label, rem)| {
                            format!("- #{id} {label}: {} left", format_duration(rem))
                        })
                        .collect();
                    ToolResult::ok(lines.join("\n"))
                }
                "cancel" => {
                    let id = arguments["id"].as_u64();
                    let label = arguments["label"].as_str();
                    let cancelled = cancel_timers(id, label);
                    if cancelled.is_empty() {
                        ToolResult::ok("No matching active timers to cancel.")
                    } else {
                        ToolResult::ok(format!("Cancelled: {}.", cancelled.join(", ")))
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
    fn formats_durations_compactly() {
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(60), "1m");
        assert_eq!(format_duration(90), "1m 30s");
        assert_eq!(format_duration(3600), "1h");
        assert_eq!(format_duration(3665), "1h 1m 5s");
    }

    #[test]
    fn starts_lists_and_cancels_timers() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (id, label) = start_timer(120, "Pasta".into(), false);
            assert_eq!(label, "Pasta");
            let active = list_timers();
            assert!(active.iter().any(|(tid, l, _)| *tid == id && l == "Pasta"));
            let cancelled = cancel_timers(Some(id), None);
            assert_eq!(cancelled, vec!["Pasta"]);
            assert!(!list_timers().iter().any(|(tid, _, _)| *tid == id));
        });
    }

    #[test]
    fn schema_validates_timer_actions() {
        let s = SetTimer.parameters_schema();
        assert!(
            schema::validate(
                &s,
                &json!({"action": "start", "seconds": 300, "label": "Tea"})
            )
            .is_ok()
        );
        assert!(schema::validate(&s, &json!({"action": "list"})).is_ok());
        assert!(schema::validate(&s, &json!({"action": "pause"})).is_err());
        assert!(SetTimer.finishes_silently(&json!({"action": "start", "seconds": 60})));
        assert!(!SetTimer.finishes_silently(&json!({"action": "list"})));
        assert!(!SetTimer.finishes_silently(&json!({"action": "cancel"})));
    }
}
