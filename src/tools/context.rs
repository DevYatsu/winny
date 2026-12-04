//! Reads the user's current context: frontmost app, active window title, and
//! (for supported browsers or Finder) the current URL or folder path.
//!
//! All AppleScripts are fixed static strings keyed by bundle identifier; no
//! user or model text is ever interpolated.

use std::time::Duration;

use dispatch2::run_on_main;
use objc2_app_kit::NSWorkspace;
use serde_json::{Value, json};
use tokio::process::Command;

use super::window_mgmt::focused_window_title;
use super::{Declaration, Permission, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

#[derive(Clone, Copy)]
enum ExtraKind {
    BrowserTab,
    FinderFolder,
}

struct AppScript {
    bundle_id: &'static str,
    kind: ExtraKind,
    script: &'static str,
}

const SCRIPTS: &[AppScript] = &[
    AppScript {
        bundle_id: "com.apple.Safari",
        kind: ExtraKind::BrowserTab,
        script: r#"tell application "Safari" to if (count of windows) > 0 then return (URL of current tab of front window) & linefeed & (name of current tab of front window)"#,
    },
    AppScript {
        bundle_id: "com.google.Chrome",
        kind: ExtraKind::BrowserTab,
        script: r#"tell application "Google Chrome" to if (count of windows) > 0 then return (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
    },
    AppScript {
        bundle_id: "company.thebrowser.Browser",
        kind: ExtraKind::BrowserTab,
        script: r#"tell application "Arc" to if (count of windows) > 0 then return (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
    },
    AppScript {
        bundle_id: "com.brave.Browser",
        kind: ExtraKind::BrowserTab,
        script: r#"tell application "Brave Browser" to if (count of windows) > 0 then return (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
    },
    AppScript {
        bundle_id: "com.microsoft.edgemac",
        kind: ExtraKind::BrowserTab,
        script: r#"tell application "Microsoft Edge" to if (count of windows) > 0 then return (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
    },
    AppScript {
        bundle_id: "com.vivaldi.Vivaldi",
        kind: ExtraKind::BrowserTab,
        script: r#"tell application "Vivaldi" to if (count of windows) > 0 then return (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
    },
    AppScript {
        bundle_id: "com.apple.finder",
        kind: ExtraKind::FinderFolder,
        script: r#"tell application "Finder" to if (count of Finder windows) > 0 then return POSIX path of (target of front Finder window as alias)"#,
    },
];

fn script_for_bundle(bundle_id: &str) -> Option<&'static AppScript> {
    SCRIPTS.iter().find(|entry| entry.bundle_id == bundle_id)
}

fn format_context(
    app_name: &str,
    window_title: Option<&str>,
    extra: Option<(ExtraKind, &str)>,
) -> String {
    let mut lines = vec![format!("App: {app_name}")];
    if let Some(title) = window_title.map(str::trim).filter(|t| !t.is_empty()) {
        lines.push(format!("Window: {title}"));
    }
    if let Some((kind, raw)) = extra {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            match kind {
                ExtraKind::BrowserTab => {
                    let mut parts = trimmed.lines();
                    if let Some(url) = parts.next().map(str::trim).filter(|s| !s.is_empty()) {
                        lines.push(format!("URL: {url}"));
                    }
                    if let Some(tab_title) = parts.next().map(str::trim).filter(|s| !s.is_empty())
                        && window_title.map(str::trim) != Some(tab_title)
                    {
                        lines.push(format!("Tab: {tab_title}"));
                    }
                }
                ExtraKind::FinderFolder => {
                    lines.push(format!("Folder: {trimmed}"));
                }
            }
        }
    }
    lines.join("\n")
}

/// Reads the frontmost app, active window title, and browser URL or Finder folder.
pub struct GetActiveContext;

impl Tool for GetActiveContext {
    fn name(&self) -> &'static str {
        "get_active_context"
    }

    fn description(&self) -> &'static str {
        "Read frontmost app, window title, and current browser URL or Finder folder. Use for \
         \"this page/tab/window/folder\"."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Read,
            permissions: &[Permission::Accessibility, Permission::Automation],
            timeout: Duration::from_secs(10),
            output_cap: 2048,
            always_needs_approval: false,
            reads_untrusted: true,
        }
    }

    fn preview(&self, _arguments: &Value) -> Preview {
        Preview {
            title: "Read active context".into(),
            input: String::new(),
        }
    }

    fn execute(&self, _arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let snapshot = run_on_main(|_| {
                let front = NSWorkspace::sharedWorkspace().frontmostApplication()?;
                let name = front.localizedName()?.to_string();
                let bundle = front.bundleIdentifier().map(|b| b.to_string());
                let pid = front.processIdentifier();
                let title = focused_window_title(pid);
                Some((name, bundle, title))
            });

            let Some((app_name, bundle_id, window_title)) = snapshot else {
                return ToolResult::error(
                    "no_frontmost_app",
                    "Could not determine the active app.",
                );
            };

            let mut extra_output: Option<(ExtraKind, String)> = None;
            let mut note: Option<&'static str> = None;

            if let Some(entry) = bundle_id.as_deref().and_then(script_for_bundle) {
                match Command::new("/usr/bin/osascript")
                    .args(["-e", entry.script])
                    .kill_on_drop(true)
                    .output()
                    .await
                {
                    Ok(out) if out.status.success() => {
                        let text = String::from_utf8_lossy(&out.stdout).into_owned();
                        extra_output = Some((entry.kind, text));
                    }
                    Ok(out) => {
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        if stderr.contains("-1743") {
                            note = Some(
                                "Note: Automation permission is needed to read the URL or folder.",
                            );
                        }
                    }
                    Err(_) => {}
                }
            }

            let mut result = format_context(
                &app_name,
                window_title.as_deref(),
                extra_output.as_ref().map(|(k, v)| (*k, v.as_str())),
            );
            if let Some(note) = note {
                result.push('\n');
                result.push_str(note);
            }
            ToolResult::ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_output_as_untrusted_read() {
        let d = GetActiveContext.declaration();
        assert_eq!(d.risk, Risk::Read);
        assert!(d.reads_untrusted);
        assert!(!d.always_needs_approval);
    }

    #[test]
    fn formats_browser_and_finder_context_cleanly() {
        let browser = format_context(
            "Safari",
            Some("Rust Docs"),
            Some((
                ExtraKind::BrowserTab,
                "https://doc.rust-lang.org\nRust Docs",
            )),
        );
        assert_eq!(
            browser,
            "App: Safari\nWindow: Rust Docs\nURL: https://doc.rust-lang.org"
        );

        let finder = format_context(
            "Finder",
            Some("winny"),
            Some((ExtraKind::FinderFolder, "/Users/yanis/Programming/winny\n")),
        );
        assert_eq!(
            finder,
            "App: Finder\nWindow: winny\nFolder: /Users/yanis/Programming/winny"
        );
    }

    #[test]
    fn resolves_known_browser_and_finder_bundle_ids() {
        assert!(script_for_bundle("com.apple.Safari").is_some());
        assert!(script_for_bundle("com.google.Chrome").is_some());
        assert!(script_for_bundle("company.thebrowser.Browser").is_some());
        assert!(script_for_bundle("com.apple.finder").is_some());
        assert!(script_for_bundle("com.apple.Notes").is_none());
    }
}
