//! Everyday computer actions: opening and quitting apps, controlling whatever
//! is playing, the volume, and a few system switches.
//!
//! The model picks an action from a fixed list. It never supplies script
//! text: app names are matched against the apps installed, and numbers are
//! formatted by winny.

use std::ffi::{CString, c_void};
use std::path::{Path, PathBuf};
use std::time::Duration;

use dispatch2::run_on_main;
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};
use serde_json::{Value, json};
use tokio::process::Command;

use super::{Declaration, Permission, Preview, Risk, Tool, ToolResult};
use crate::listen::audio;
use crate::llm::BoxFuture;

/// Where macOS keeps applications.
const APP_FOLDERS: [&str; 5] = [
    "/Applications",
    "/Applications/Utilities",
    "/System/Applications",
    "/System/Applications/Utilities",
    "/System/Library/CoreServices",
];

fn declaration(permissions: &'static [Permission]) -> Declaration {
    Declaration {
        risk: Risk::Write,
        permissions,
        // Long enough to answer a first permission prompt.
        timeout: Duration::from_secs(30),
        output_cap: 1024,
        always_needs_approval: false,
        reads_untrusted: false,
    }
}

fn action(arguments: &Value) -> &str {
    arguments["action"].as_str().unwrap_or_default()
}

async fn run(program: &str, arguments: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(arguments)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Lowercase letters and digits only, so "VS Code" meets "Visual Studio Code"
/// halfway and "spotify" meets "Spotify.app".
fn simplify(name: &str) -> String {
    name.trim_end_matches(".app")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect()
}

/// The installed app that best matches what the user said: the same name,
/// then a name that starts with it, then one that contains it. Shorter names
/// win ties, so "Music" picks Music before "Music Recognition".
fn best_match<'a, T>(wanted: &str, apps: &'a [(String, T)]) -> Option<&'a T> {
    let wanted = simplify(wanted);
    if wanted.is_empty() {
        return None;
    }
    let rank = |name: &str| {
        let name = simplify(name);
        if name == wanted {
            Some(0)
        } else if name.starts_with(&wanted) {
            Some(1)
        } else if name.contains(&wanted) {
            Some(2)
        } else {
            None
        }
    };
    apps.iter()
        .filter_map(|(name, path)| rank(name).map(|r| (r, name.len(), path)))
        .min_by_key(|(r, len, _)| (*r, *len))
        .map(|(_, _, path)| path)
}

fn installed_apps() -> Vec<(String, PathBuf)> {
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Applications"));
    let folders = APP_FOLDERS.iter().map(PathBuf::from).chain(home);
    folders
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.strip_suffix(".app")?.to_owned();
            Some((name, entry.path()))
        })
        .collect()
}

fn app_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn app_argument() -> Value {
    json!({"type": "object", "properties": {"name": {
        "type": "string",
        "maxLength": 80,
        "description": "The app's name as the user would say it, such as Spotify, Safari, \
                        Notes, Calendar, Terminal or System Settings",
    }}, "required": ["name"]})
}

/// Opens an installed app, or brings it to the front.
pub struct OpenApp;

impl Tool for OpenApp {
    fn name(&self) -> &'static str {
        "open_app"
    }

    fn description(&self) -> &'static str {
        "Open an application installed on this Mac, or bring it to the front. Use it for apps \
         (Spotify, Safari, Notes, Finder, System Settings...), open_url for websites, and \
         open_settings for winny's own settings."
    }

    fn parameters_schema(&self) -> Value {
        app_argument()
    }

    fn declaration(&self) -> Declaration {
        declaration(&[])
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: "Open app".into(),
            input: arguments["name"].as_str().unwrap_or_default().into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let wanted = arguments["name"].as_str().unwrap_or_default();
            let apps = installed_apps();
            let target = match best_match(wanted, &apps) {
                Some(path) => path.to_string_lossy().into_owned(),
                // LaunchServices also knows apps in folders not searched here.
                None => wanted.trim().to_owned(),
            };
            match run("/usr/bin/open", &["-a", &target]).await {
                Ok(_) => ToolResult::ok(format!("Opened {}.", app_name(Path::new(&target)))),
                Err(_) => ToolResult::error(
                    "app_not_found",
                    format!(
                        "No installed app is called “{wanted}”. If it is a website, use open_url."
                    ),
                ),
            }
        })
    }
}

/// How deep under the home folder a name is looked for, and how many
/// entries at most: a search must answer within a moment.
const SEARCH_DEPTH: usize = 5;
const SEARCH_ENTRIES: usize = 60_000;

/// Files that would run instead of opening, unless an app is named to open
/// them with: an app, a script or an installer.
const RUNS: [&str; 13] = [
    "app",
    "command",
    "sh",
    "zsh",
    "bash",
    "tool",
    "workflow",
    "pkg",
    "mpkg",
    "scpt",
    "applescript",
    "terminal",
    "jar",
];

/// Apps that run a script they open, rather than show it.
const RUNNERS: [&str; 9] = [
    "terminal",
    "iterm",
    "warp",
    "ghostty",
    "scripteditor",
    "automator",
    "installer",
    "pythonlauncher",
    "kitty",
];

fn runs_scripts(app: &str) -> bool {
    let app = simplify(app);
    RUNNERS.iter().any(|runner| app.starts_with(runner))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Folder,
    File,
    Any,
}

/// Finds a folder or file the user named, from a path or by name under the
/// home folder. A breadth-first walk finds the shallowest match first, which
/// is the one people mean: ~/Programming before ~/Old/x/Programming. Hidden
/// folders and ~/Library are skipped.
fn find_path(wanted: &str, kind: Kind, home: &Path) -> Option<PathBuf> {
    let wanted = wanted.trim();
    let expanded = match wanted.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if wanted == "~" => home.to_path_buf(),
        None => PathBuf::from(wanted),
    };
    let fits = |path: &Path| match kind {
        Kind::Folder => path.is_dir(),
        Kind::File => path.is_file(),
        Kind::Any => path.exists(),
    };
    if expanded.is_absolute() {
        return fits(&expanded).then_some(expanded);
    }
    let name = wanted.to_lowercase();
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let mut queue = std::collections::VecDeque::from([(home.to_path_buf(), 0)]);
    let mut seen = 0;
    while let Some((folder, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            seen += 1;
            if seen > SEARCH_ENTRIES {
                return None;
            }
            let file_name = entry.file_name().to_string_lossy().to_lowercase();
            let path = entry.path();
            if file_name == name && fits(&path) {
                return Some(path);
            }
            let hidden = file_name.starts_with('.');
            let library = depth == 0 && file_name == "library";
            // Symbolic links are not followed, so the walk cannot loop.
            let walkable = entry.file_type().is_ok_and(|t| t.is_dir());
            if walkable && !hidden && !library && depth + 1 < SEARCH_DEPTH {
                queue.push_back((path, depth + 1));
            }
        }
    }
    None
}

fn would_run(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let executable = path.is_file()
        && path
            .metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    RUNS.contains(&extension.as_str()) || executable
}

/// Opens a folder or file, in Finder or in the app the user names.
pub struct OpenPath;

impl Tool for OpenPath {
    fn name(&self) -> &'static str {
        "open_path"
    }

    fn description(&self) -> &'static str {
        "Open a file or folder by name or path (searched under ~). Pass `app` only if named \
         (app=\"Finder\" reveals a file)."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {
            "name": {"type": "string", "maxLength": 255, "description": "A name or a path"},
            "kind": {"type": "string", "enum": ["folder", "file", "any"]},
            "app": {"type": "string", "maxLength": 80, "description": "Only if the user names one"},
        }, "required": ["name"]})
    }

    fn declaration(&self) -> Declaration {
        declaration(&[])
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let app = arguments["app"]
            .as_str()
            .map(|a| format!(" in {a}"))
            .unwrap_or_default();
        Preview {
            title: format!("Open{app}"),
            input: arguments["name"].as_str().unwrap_or_default().into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
                return ToolResult::error("no_home", "HOME is not set");
            };
            let wanted = arguments["name"].as_str().unwrap_or_default().to_owned();
            let kind = match arguments["kind"].as_str() {
                Some("folder") => Kind::Folder,
                Some("file") => Kind::File,
                _ => Kind::Any,
            };
            let search = (wanted.clone(), home);
            let found = tokio::task::spawn_blocking(move || find_path(&search.0, kind, &search.1))
                .await
                .ok()
                .flatten();
            let Some(path) = found else {
                return ToolResult::error(
                    "not_found",
                    format!("Nothing named “{wanted}” was found in the home folder."),
                );
            };
            let target = path.to_string_lossy().into_owned();
            let app = arguments["app"]
                .as_str()
                .map(str::trim)
                .filter(|a| !a.is_empty());
            let finder = app.is_some_and(|a| simplify(a) == "finder");
            // A script opened by an app that runs scripts would run unapproved.
            if path.is_file() && would_run(&path) && app.is_none_or(runs_scripts) {
                return ToolResult::error(
                    "would_run",
                    format!(
                        "{target} is a program or script: opening it would run it. To run it, \
                         propose it with run_command so the user can approve it."
                    ),
                );
            }
            let outcome = match app {
                // Finder shows a file in its folder rather than opening it.
                Some(_) if finder && path.is_file() => run("/usr/bin/open", &["-R", &target]).await,
                Some(_) if finder => run("/usr/bin/open", &[&target]).await,
                Some(name) => {
                    let apps = installed_apps();
                    let with = best_match(name, &apps)
                        .map_or_else(|| name.to_owned(), |p| p.to_string_lossy().into_owned());
                    run("/usr/bin/open", &["-a", &with, &target]).await
                }
                None => run("/usr/bin/open", &[&target]).await,
            };
            match outcome {
                Ok(_) => ToolResult::ok(format!("Opened {target}")),
                Err(e) => ToolResult::error("open_failed", e),
            }
        })
    }
}

/// Asks a running app to quit, as Command-Q would. The app still asks about
/// unsaved work itself.
pub struct QuitApp;

impl Tool for QuitApp {
    fn name(&self) -> &'static str {
        "quit_app"
    }

    fn description(&self) -> &'static str {
        "Quit a running application, as Command-Q would. It still asks to save unsaved work."
    }

    fn parameters_schema(&self) -> Value {
        app_argument()
    }

    fn declaration(&self) -> Declaration {
        declaration(&[])
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: "Quit app".into(),
            input: arguments["name"].as_str().unwrap_or_default().into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            // The user now decides what plays: winny's own pause is undone by them.
            audio::forget_players();
            let wanted = arguments["name"].as_str().unwrap_or_default().to_owned();
            let quit = run_on_main(move |_| {
                let running = NSWorkspace::sharedWorkspace().runningApplications();
                let apps: Vec<(String, usize)> = running
                    .iter()
                    .enumerate()
                    // Only apps with a Dock icon: never the Dock, a background
                    // agent or winny itself.
                    .filter(|(_, app)| {
                        app.activationPolicy() == NSApplicationActivationPolicy::Regular
                    })
                    .filter_map(|(i, app)| Some((app.localizedName()?.to_string(), i)))
                    .collect();
                let index = *best_match(&wanted, &apps)?;
                let app = running.objectAtIndex(index);
                let name = app
                    .localizedName()
                    .map(|n| n.to_string())
                    .unwrap_or_default();
                Some((name, app.terminate()))
            });
            match quit {
                Some((name, true)) => ToolResult::ok(format!("Asked {name} to quit.")),
                Some((name, false)) => {
                    ToolResult::error("quit_refused", format!("{name} did not accept to quit"))
                }
                None => ToolResult::error("app_not_running", "No running app has that name."),
            }
        })
    }
}

/// MediaRemote's commands, the ones the system's media keys send.
#[derive(Clone, Copy)]
enum Media {
    Play = 0,
    Pause = 1,
    Toggle = 2,
    Next = 4,
    Previous = 5,
}

/// Sends a command to whatever is playing: music, a video in the browser, a
/// podcast. Returns false when the private framework is not available.
fn media_remote(command: Media) -> bool {
    type Send = unsafe extern "C" fn(u32, *const c_void) -> bool;
    let (Ok(path), Ok(symbol)) = (
        CString::new("/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote"),
        CString::new("MRMediaRemoteSendCommand"),
    ) else {
        return false;
    };
    // SAFETY: dlopen and dlsym only read these C strings. The symbol has had
    // this signature since macOS 10.12; a missing one returns null, checked.
    unsafe {
        let library = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
        if library.is_null() {
            return false;
        }
        let function = libc::dlsym(library, symbol.as_ptr());
        if function.is_null() {
            return false;
        }
        let send: Send = std::mem::transmute(function);
        send(command as u32, std::ptr::null())
    }
}

/// The hardware media key, the fallback. It needs Accessibility access.
fn media_key(key: Key) -> Result<(), String> {
    run_on_main(move |_| {
        let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;
        enigo.key(key, Direction::Click).map_err(|e| e.to_string())
    })
}

/// Controls whatever is playing, in any app or browser tab.
pub struct MediaControl;

impl Tool for MediaControl {
    fn name(&self) -> &'static str {
        "media_control"
    }

    fn description(&self) -> &'static str {
        "Control whatever is playing on the Mac, in any app or browser tab: music, videos, \
         podcasts. pause stops it, play resumes it, next and previous change track. Prefer \
         this to spotify_control unless the user names Spotify."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"action": {
            "type": "string",
            "enum": ["play", "pause", "toggle", "next", "previous"],
        }}, "required": ["action"]})
    }

    fn declaration(&self) -> Declaration {
        declaration(&[Permission::Accessibility])
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: format!("Media: {}", action(arguments)),
            input: String::new(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            // The user now decides what plays: winny's own pause is undone by them.
            audio::forget_players();
            let (command, key) = match action(&arguments) {
                "play" => (Media::Play, Key::MediaPlayPause),
                "pause" => (Media::Pause, Key::MediaPlayPause),
                "next" => (Media::Next, Key::MediaNextTrack),
                "previous" => (Media::Previous, Key::MediaPrevTrack),
                _ => (Media::Toggle, Key::MediaPlayPause),
            };
            if media_remote(command) {
                return ToolResult::ok("Done.");
            }
            match media_key(key) {
                Ok(()) => ToolResult::ok("Pressed the media key."),
                Err(e) => ToolResult::error("media_failed", e),
            }
        })
    }
}

/// The system output volume.
pub struct Volume;

impl Tool for Volume {
    fn name(&self) -> &'static str {
        "set_volume"
    }

    fn description(&self) -> &'static str {
        "Change the Mac's sound volume: set a level from 0 to 100, turn it up or down by 10, \
         mute or unmute. Returns the new level."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {
            "action": {"type": "string", "enum": ["set", "up", "down", "mute", "unmute"]},
            "level": {"type": "integer", "description": "0 to 100, for set"},
        }, "required": ["action"]})
    }

    fn declaration(&self) -> Declaration {
        declaration(&[])
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: format!("Volume: {}", action(arguments)),
            input: arguments["level"]
                .as_u64()
                .map(|l| l.to_string())
                .unwrap_or_default(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            const CURRENT: &str = "output volume of (get volume settings)";
            let change = match action(&arguments) {
                "set" => {
                    let level = arguments["level"].as_u64().unwrap_or(50).min(100);
                    format!("set volume output volume {level} without output muted")
                }
                "up" => format!("set volume output volume (({CURRENT}) + 10) without output muted"),
                "down" => format!("set volume output volume (({CURRENT}) - 10)"),
                "mute" => "set volume with output muted".into(),
                _ => "set volume without output muted".into(),
            };
            match run("/usr/bin/osascript", &["-e", &change, "-e", CURRENT]).await {
                Ok(level) => ToolResult::ok(format!("Volume is {level} out of 100.")),
                Err(e) => ToolResult::error("volume_failed", e),
            }
        })
    }
}

/// System switches that need no confirmation and lose nothing.
pub struct SystemAction;

impl Tool for SystemAction {
    fn name(&self) -> &'static str {
        "system_action"
    }

    fn description(&self) -> &'static str {
        "lock_screen locks the Mac; sleep_display turns the screen off; dark_mode and \
         light_mode switch the appearance."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"action": {
            "type": "string",
            "enum": ["lock_screen", "sleep_display", "dark_mode", "light_mode"],
        }}, "required": ["action"]})
    }

    fn declaration(&self) -> Declaration {
        declaration(&[Permission::Accessibility, Permission::Automation])
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: action(arguments).replace('_', " "),
            input: String::new(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let appearance = |dark: bool| {
                format!(
                    "tell application \"System Events\" to tell appearance preferences to set \
                     dark mode to {dark}"
                )
            };
            let result = match action(&arguments) {
                // Control-Command-Q, the system's Lock Screen shortcut.
                "lock_screen" => run_on_main(|_| {
                    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;
                    enigo
                        .key(Key::Control, Direction::Press)
                        .map_err(|e| e.to_string())?;
                    enigo
                        .key(Key::Meta, Direction::Press)
                        .map_err(|e| e.to_string())?;
                    let pressed = enigo.key(Key::Unicode('q'), Direction::Click);
                    let _ = enigo.key(Key::Meta, Direction::Release);
                    let _ = enigo.key(Key::Control, Direction::Release);
                    pressed.map_err(|e| e.to_string())
                }),
                "sleep_display" => run("/usr/bin/pmset", &["displaysleepnow"]).await.map(drop),
                "dark_mode" => run("/usr/bin/osascript", &["-e", &appearance(true)])
                    .await
                    .map(drop),
                "light_mode" => run("/usr/bin/osascript", &["-e", &appearance(false)])
                    .await
                    .map(drop),
                other => Err(format!("unknown action {other}")),
            };
            match result {
                Ok(()) => ToolResult::ok("Done."),
                Err(e) if e.contains("-1743") => ToolResult::error(
                    "automation_denied",
                    "winny may not control System Events. Tell the user to allow it in System \
                     Settings, Privacy & Security, Automation.",
                ),
                Err(e) => ToolResult::error("system_failed", e),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema;

    fn apps(names: &[&str]) -> Vec<(String, PathBuf)> {
        names
            .iter()
            .map(|n| {
                (
                    n.to_string(),
                    PathBuf::from(format!("/Applications/{n}.app")),
                )
            })
            .collect()
    }

    #[test]
    fn spoken_names_find_the_installed_app() {
        let installed = apps(&[
            "Music",
            "Music Recognition",
            "Visual Studio Code",
            "Spotify",
            "System Settings",
        ]);
        let found = |name| best_match(name, &installed).map(|p| app_name(p));
        assert_eq!(found("spotify").as_deref(), Some("Spotify"));
        assert_eq!(found("music").as_deref(), Some("Music"));
        assert_eq!(
            found("visual studio").as_deref(),
            Some("Visual Studio Code")
        );
        assert_eq!(found("system settings").as_deref(), Some("System Settings"));
        assert_eq!(found("youtube"), None);
        assert_eq!(found("  "), None);
    }

    #[test]
    fn names_find_the_shallowest_folder_and_skip_hidden_ones() {
        let home = std::env::temp_dir().join(format!("winny-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for folder in [
            "Old/x/Programming",
            "Programming",
            ".hidden/notes",
            "Library/notes",
            "a/b/notes",
        ] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        std::fs::write(home.join("a/report.pdf"), "x").unwrap();
        assert_eq!(
            find_path("programming", Kind::Folder, &home),
            Some(home.join("Programming"))
        );
        assert_eq!(
            find_path("notes", Kind::Folder, &home),
            Some(home.join("a/b/notes"))
        );
        assert_eq!(
            find_path("report.pdf", Kind::File, &home),
            Some(home.join("a/report.pdf"))
        );
        assert_eq!(find_path("report.pdf", Kind::Folder, &home), None);
        assert_eq!(
            find_path("~/Programming", Kind::Any, &home),
            Some(home.join("Programming"))
        );
        assert_eq!(find_path("../etc", Kind::Any, &home), None);
        let script = home.join("a/run.command");
        std::fs::write(&script, "x").unwrap();
        assert!(would_run(&script));
        assert!(!would_run(&home.join("a/report.pdf")));
        assert!(
            runs_scripts("Terminal") && runs_scripts("iTerm2") && runs_scripts("Script Editor")
        );
        assert!(!runs_scripts("Visual Studio Code") && !runs_scripts("TextEdit"));
    }

    #[test]
    fn only_listed_actions_pass_the_schema() {
        assert!(
            schema::validate(
                &MediaControl.parameters_schema(),
                &json!({"action": "pause"})
            )
            .is_ok()
        );
        assert!(
            schema::validate(&MediaControl.parameters_schema(), &json!({"action": "rm"})).is_err()
        );
        assert!(
            schema::validate(
                &Volume.parameters_schema(),
                &json!({"action": "set", "level": 30})
            )
            .is_ok()
        );
        assert!(
            schema::validate(
                &SystemAction.parameters_schema(),
                &json!({"action": "shutdown"})
            )
            .is_err()
        );
    }
}
