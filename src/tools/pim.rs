//! Apple Calendar and Reminders integration through fixed AppleScripts using
//! `on run argv` so model arguments are never interpolated into script syntax.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

use super::{Declaration, Permission, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

const NOT_AUTHORIZED: &str = "-1743";
const MAX_DAYS: u64 = 14;
const MAX_DURATION_MINUTES: u64 = 24 * 60;

const CALENDAR_LIST_SCRIPT: &str = r#"on run argv
    set numDays to (item 1 of argv) as integer
    set startDate to current date
    set hours of startDate to 0
    set minutes of startDate to 0
    set seconds of startDate to 0
    set endDate to startDate + (numDays * days)
    set outLines to {}
    tell application "Calendar"
        repeat with cal in calendars
            set calName to name of cal
            set evts to (every event of cal whose start date ≥ startDate and start date < endDate)
            repeat with ev in evts
                set s to summary of ev
                set st to (start date of ev) as string
                set en to (end date of ev) as string
                set end of outLines to ("- [" & calName & "] " & s & " (" & st & " - " & en & ")")
            end repeat
        end repeat
    end tell
    set AppleScript's text item delimiters to linefeed
    return outLines as text
end run"#;

const CALENDAR_CREATE_SCRIPT: &str = r#"on run argv
    set evTitle to item 1 of argv
    set y to (item 2 of argv) as integer
    set mo to (item 3 of argv) as integer
    set d to (item 4 of argv) as integer
    set hh to (item 5 of argv) as integer
    set mm to (item 6 of argv) as integer
    set durMins to (item 7 of argv) as integer
    set calName to item 8 of argv
    set loc to item 9 of argv

    set startDate to current date
    set day of startDate to 1
    set year of startDate to y
    set month of startDate to mo
    set day of startDate to d
    set hours of startDate to hh
    set minutes of startDate to mm
    set seconds of startDate to 0
    set endDate to startDate + (durMins * minutes)

    tell application "Calendar"
        if calName is not "" then
            set targetCal to calendar calName
        else
            set targetCal to first calendar whose writable is true
        end if
        tell targetCal
            if loc is not "" then
                make new event at end with properties {summary:evTitle, start date:startDate, end date:endDate, location:loc}
            else
                make new event at end with properties {summary:evTitle, start date:startDate, end date:endDate}
            end if
        end tell
        return name of targetCal
    end tell
end run"#;

const REMINDERS_LIST_SCRIPT: &str = r#"on run argv
    set listName to item 1 of argv
    set outLines to {}
    tell application "Reminders"
        if listName is not "" then
            set targetLists to {list listName}
        else
            set targetLists to every list
        end if
        repeat with l in targetLists
            set lname to name of l
            set rems to (every reminder of l whose completed is false)
            repeat with r in rems
                set rname to name of r
                set end of outLines to ("- [" & lname & "] " & rname)
            end repeat
        end repeat
    end tell
    set AppleScript's text item delimiters to linefeed
    return outLines as text
end run"#;

const REMINDERS_ADD_SCRIPT: &str = r#"on run argv
    set remTitle to item 1 of argv
    set listName to item 2 of argv
    set remNotes to item 3 of argv
    tell application "Reminders"
        if listName is not "" then
            set targetList to list listName
        else
            set targetList to default list
        end if
        tell targetList
            if remNotes is not "" then
                make new reminder with properties {name:remTitle, body:remNotes}
            else
                make new reminder with properties {name:remTitle}
            end if
        end tell
        return name of targetList
    end tell
end run"#;

const REMINDERS_COMPLETE_SCRIPT: &str = r#"on run argv
    set wanted to item 1 of argv
    tell application "Reminders"
        repeat with l in every list
            set matches to (every reminder of l whose completed is false and name is wanted)
            if (count of matches) > 0 then
                set completed of (item 1 of matches) to true
                return name of l
            end if
        end repeat
    end tell
    return ""
end run"#;

/// Parses `YYYY-MM-DD HH:MM` (or `YYYY-MM-DDTHH:MM`) into `(year, month, day, hour, minute)`.
fn parse_datetime(input: &str) -> Result<(u32, u32, u32, u32, u32), &'static str> {
    let trimmed = input.trim();
    let (date_part, time_part) = trimmed
        .split_once(' ')
        .or_else(|| trimmed.split_once('T'))
        .ok_or("start must be formatted as YYYY-MM-DD HH:MM")?;

    let mut d = date_part.split('-');
    let year: u32 = d
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or("invalid year in start")?;
    let month: u32 = d
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or("invalid month in start")?;
    let day: u32 = d
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or("invalid day in start")?;
    if d.next().is_some()
        || !(2000..=2100).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
    {
        return Err("date out of range in start");
    }

    let mut t = time_part.split(':');
    let hour: u32 = t
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or("invalid hour in start")?;
    let minute: u32 = t
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or("invalid minute in start")?;
    if hour > 23 || minute > 59 {
        return Err("time out of range in start");
    }

    Ok((year, month, day, hour, minute))
}

async fn run_osascript(app_label: &str, script: &str, args: &[&str]) -> Result<String, ToolResult> {
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args(["-e", script, "--"]).args(args).kill_on_drop(true);
    match cmd.output().await {
        Ok(out) if out.status.success() => {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if stderr.contains(NOT_AUTHORIZED) {
                Err(ToolResult::error(
                    "automation_denied",
                    format!(
                        "winny may not access {app_label}. Tell the user to allow it in System \
                         Settings, Privacy & Security, Automation."
                    ),
                ))
            } else {
                Err(ToolResult::error("pim_failed", stderr.trim().to_owned()))
            }
        }
        Err(e) => Err(ToolResult::error("pim_failed", e.to_string())),
    }
}

/// Lists upcoming Apple Calendar events and creates new events.
pub struct Calendar;

impl Tool for Calendar {
    fn name(&self) -> &'static str {
        "calendar"
    }

    fn description(&self) -> &'static str {
        "Read upcoming Apple Calendar events (action \"list\") or create a new event (action \
         \"create\" with title and start formatted as YYYY-MM-DD HH:MM)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "create"]
                },
                "days": {
                    "type": "integer",
                    "description": "Number of days ahead to list (1 to 14, default 1 = today)"
                },
                "title": {
                    "type": "string",
                    "maxLength": 160,
                    "description": "Event title (required for create)"
                },
                "start": {
                    "type": "string",
                    "maxLength": 32,
                    "description": "Start time as YYYY-MM-DD HH:MM in local time (required for create)"
                },
                "duration_minutes": {
                    "type": "integer",
                    "description": "Event duration in minutes (default 60)"
                },
                "calendar": {
                    "type": "string",
                    "maxLength": 80,
                    "description": "Optional calendar name"
                },
                "location": {
                    "type": "string",
                    "maxLength": 160,
                    "description": "Optional event location"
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
        let input = match action {
            "create" => {
                let mut parts = vec![format!(
                    "{} @ {}",
                    arguments["title"].as_str().unwrap_or_default(),
                    arguments["start"].as_str().unwrap_or_default()
                )];
                if let Some(dur) = arguments["duration_minutes"].as_u64() {
                    parts.push(format!("duration: {dur}m"));
                }
                if let Some(cal) = arguments["calendar"].as_str().filter(|s| !s.is_empty()) {
                    parts.push(format!("calendar: {cal}"));
                }
                if let Some(loc) = arguments["location"].as_str().filter(|s| !s.is_empty()) {
                    parts.push(format!("location: {loc}"));
                }
                parts.join("\n")
            }
            _ => format!("{} day(s)", arguments["days"].as_u64().unwrap_or(1)),
        };
        Preview {
            title: format!("Calendar: {action}"),
            input,
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            match arguments["action"].as_str().unwrap_or_default() {
                "list" => {
                    let days = arguments["days"].as_u64().unwrap_or(1).clamp(1, MAX_DAYS);
                    let days_str = days.to_string();
                    match run_osascript("Calendar", CALENDAR_LIST_SCRIPT, &[&days_str]).await {
                        Ok(out) if out.is_empty() => {
                            ToolResult::ok(format!("No events in the next {days} day(s)."))
                        }
                        Ok(out) => ToolResult::ok(out),
                        Err(err) => err,
                    }
                }
                "create" => {
                    let title = arguments["title"].as_str().unwrap_or_default().trim();
                    if title.is_empty() {
                        return ToolResult::error("invalid_arguments", "title is required");
                    }
                    let start_raw = arguments["start"].as_str().unwrap_or_default();
                    let (y, mo, d, hh, mm) = match parse_datetime(start_raw) {
                        Ok(parts) => parts,
                        Err(msg) => return ToolResult::error("invalid_arguments", msg),
                    };
                    let dur = arguments["duration_minutes"]
                        .as_u64()
                        .unwrap_or(60)
                        .clamp(5, MAX_DURATION_MINUTES);
                    let cal = arguments["calendar"].as_str().unwrap_or_default().trim();
                    let loc = arguments["location"].as_str().unwrap_or_default().trim();
                    let (ys, mos, ds, hhs, mms, durs) = (
                        y.to_string(),
                        mo.to_string(),
                        d.to_string(),
                        hh.to_string(),
                        mm.to_string(),
                        dur.to_string(),
                    );
                    match run_osascript(
                        "Calendar",
                        CALENDAR_CREATE_SCRIPT,
                        &[title, &ys, &mos, &ds, &hhs, &mms, &durs, cal, loc],
                    )
                    .await
                    {
                        Ok(cal_used) => ToolResult::ok(format!(
                            "Added “{title}” on {start_raw} ({dur} min) to {cal_used}."
                        )),
                        Err(err) => err,
                    }
                }
                _ => ToolResult::error("invalid_arguments", "unknown action"),
            }
        })
    }
}

/// Lists, adds, and completes Apple Reminders.
pub struct Reminders;

impl Tool for Reminders {
    fn name(&self) -> &'static str {
        "reminders"
    }

    fn description(&self) -> &'static str {
        "Manage Apple Reminders: list incomplete reminders (action \"list\"), add a reminder \
         (action \"add\" with title), or mark one complete (action \"complete\" with exact title)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "add", "complete"]
                },
                "title": {
                    "type": "string",
                    "maxLength": 160,
                    "description": "Reminder title (required for add and complete)"
                },
                "list": {
                    "type": "string",
                    "maxLength": 80,
                    "description": "Optional reminder list name"
                },
                "notes": {
                    "type": "string",
                    "maxLength": 500,
                    "description": "Optional notes (for add)"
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
        let mut parts = Vec::new();
        if let Some(title) = arguments["title"].as_str().filter(|s| !s.is_empty()) {
            parts.push(title.to_owned());
        }
        if let Some(list) = arguments["list"].as_str().filter(|s| !s.is_empty()) {
            parts.push(format!("list: {list}"));
        }
        if let Some(notes) = arguments["notes"].as_str().filter(|s| !s.is_empty()) {
            parts.push(notes.to_owned());
        }
        Preview {
            title: format!("Reminders: {action}"),
            input: parts.join("\n"),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            match arguments["action"].as_str().unwrap_or_default() {
                "list" => {
                    let list = arguments["list"].as_str().unwrap_or_default().trim();
                    match run_osascript("Reminders", REMINDERS_LIST_SCRIPT, &[list]).await {
                        Ok(out) if out.is_empty() => ToolResult::ok("No incomplete reminders."),
                        Ok(out) => ToolResult::ok(out),
                        Err(err) => err,
                    }
                }
                "add" => {
                    let title = arguments["title"].as_str().unwrap_or_default().trim();
                    if title.is_empty() {
                        return ToolResult::error("invalid_arguments", "title is required");
                    }
                    let list = arguments["list"].as_str().unwrap_or_default().trim();
                    let notes = arguments["notes"].as_str().unwrap_or_default().trim();
                    match run_osascript("Reminders", REMINDERS_ADD_SCRIPT, &[title, list, notes])
                        .await
                    {
                        Ok(list_used) => {
                            ToolResult::ok(format!("Added reminder “{title}” to {list_used}."))
                        }
                        Err(err) => err,
                    }
                }
                "complete" => {
                    let title = arguments["title"].as_str().unwrap_or_default().trim();
                    if title.is_empty() {
                        return ToolResult::error("invalid_arguments", "title is required");
                    }
                    match run_osascript("Reminders", REMINDERS_COMPLETE_SCRIPT, &[title]).await {
                        Ok(list_used) if !list_used.is_empty() => {
                            ToolResult::ok(format!("Completed “{title}” in {list_used}."))
                        }
                        Ok(_) => ToolResult::error(
                            "reminder_not_found",
                            format!("No incomplete reminder named “{title}” was found."),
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
    fn parses_valid_datetimes_and_rejects_bad_ones() {
        assert_eq!(
            parse_datetime("2026-12-05 14:30"),
            Ok((2026, 12, 5, 14, 30))
        );
        assert_eq!(parse_datetime("2026-01-09T08:05"), Ok((2026, 1, 9, 8, 5)));
        assert!(parse_datetime("2026-13-05 14:30").is_err());
        assert!(parse_datetime("2026-12-05 25:00").is_err());
        assert!(parse_datetime("tomorrow").is_err());
    }

    #[test]
    fn schemas_validate_calendar_and_reminders() {
        let cal = Calendar.parameters_schema();
        assert!(schema::validate(&cal, &json!({"action": "list", "days": 3})).is_ok());
        assert!(
            schema::validate(
                &cal,
                &json!({"action": "create", "title": "Dentist", "start": "2026-12-06 15:00"})
            )
            .is_ok()
        );
        assert!(schema::validate(&cal, &json!({"action": "delete"})).is_err());

        let rem = Reminders.parameters_schema();
        assert!(schema::validate(&rem, &json!({"action": "add", "title": "Buy milk"})).is_ok());
        assert!(
            schema::validate(&rem, &json!({"action": "complete", "title": "Buy milk"})).is_ok()
        );
        assert!(schema::validate(&rem, &json!({"action": "purge"})).is_err());
    }
}
