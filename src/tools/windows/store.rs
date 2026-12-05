//! Keeps the user's windows under `~/.config/winny/windows/<name>/`: the page
//! as the model wrote it, its size and whether it was open, and the data the
//! page saved. Every write replaces a whole file atomically.

use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{self as windows, HostAction, HostCommand, WindowInfo};

const PAGE: &str = "page.html";
const INFO: &str = "window.json";
const DATA: &str = "data.json";
const CONTROL: &str = "control.json";
const HISTORY: &str = "history";
const MAX_HISTORY: usize = 10;
const BUNDLE_DIR: &str = "App.app";
const BUNDLE_EXEC: &str = "winny-app";

static NEXT_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct WindowStore {
    root: PathBuf,
}

impl WindowStore {
    /// The store in the user's config folder.
    pub fn user() -> Result<Self, String> {
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        Ok(Self::at(PathBuf::from(home).join(".config/winny/windows")))
    }

    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    fn folder(&self, id: &str) -> Result<PathBuf, String> {
        windows::check_id(id)?;
        Ok(self.root.join(id))
    }

    /// Every window, sorted by name. Unreadable ones are skipped.
    pub fn list(&self) -> Vec<(String, WindowInfo)> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut all: Vec<_> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let id = entry.file_name().to_str()?.to_owned();
                let info = self.info(&id).ok()?;
                Some((id, info))
            })
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    pub fn exists(&self, id: &str) -> bool {
        self.folder(id)
            .is_ok_and(|folder| folder.join(PAGE).is_file())
    }

    pub fn info(&self, id: &str) -> Result<WindowInfo, String> {
        let text = read(&self.folder(id)?.join(INFO))?;
        serde_json::from_str(&text).map_err(|e| format!("window `{id}` is damaged: {e}"))
    }

    pub fn page(&self, id: &str) -> Result<String, String> {
        read(&self.folder(id)?.join(PAGE))
    }

    /// The saved data, if the page saved any.
    pub fn data(&self, id: &str) -> Option<String> {
        fs::read_to_string(self.folder(id).ok()?.join(DATA)).ok()
    }

    pub fn save_page(&self, id: &str, page: &str) -> Result<(), String> {
        let folder = self.folder(id)?;
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        write(&folder.join(PAGE), page)
    }

    pub fn save_info(&self, id: &str, info: &WindowInfo) -> Result<(), String> {
        let folder = self.folder(id)?;
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(info).map_err(|e| e.to_string())?;
        write(&folder.join(INFO), &text)
    }

    pub fn save_data(&self, id: &str, data: &str) -> Result<(), String> {
        windows::check_data(data)?;
        if !self.exists(id) {
            return Err(format!("no window named `{id}`"));
        }
        write(&self.folder(id)?.join(DATA), data)
    }

    /// Removes only the window's saved JSON data, keeping the app itself.
    pub fn clear_data(&self, id: &str) -> Result<(), String> {
        match fs::remove_file(self.folder(id)?.join(DATA)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    /// Records whether the window is on screen, to reopen it at launch.
    pub fn set_open(&self, id: &str, open: bool) -> Result<(), String> {
        let mut info = self.info(id)?;
        if info.open != open {
            info.open = open;
            self.save_info(id, &info)?;
        }
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        match fs::remove_dir_all(self.folder(id)?) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    /// Creates or updates the lightweight `.app` bundle for `id` so macOS gives
    /// this app its own Dock icon and title, returning the executable path.
    pub fn ensure_bundle(
        &self,
        id: &str,
        title: &str,
        executable: &Path,
    ) -> Result<PathBuf, String> {
        let folder = self.folder(id)?;
        let contents = folder.join(BUNDLE_DIR).join("Contents");
        let macos = contents.join("MacOS");
        fs::create_dir_all(&macos).map_err(|e| e.to_string())?;
        write(&contents.join("Info.plist"), &windows::info_plist(id, title))?;
        let link = macos.join(BUNDLE_EXEC);
        let needs_link = fs::read_link(&link).ok().as_deref() != Some(executable);
        if needs_link {
            let _ = fs::remove_file(&link);
            symlink(executable, &link).map_err(|e| format!("cannot link {}: {e}", link.display()))?;
        }
        Ok(link)
    }

    /// Writes a monotonic command for the per-app host process to pick up.
    pub fn send_command(
        &self,
        id: &str,
        action: HostAction,
        size: Option<(u32, u32)>,
    ) -> Result<(), String> {
        let folder = self.folder(id)?;
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(1, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        let prev = NEXT_SEQ.fetch_max(now, Ordering::Relaxed);
        let seq = if now > prev {
            now
        } else {
            NEXT_SEQ.fetch_add(1, Ordering::Relaxed) + 1
        };
        let cmd = HostCommand {
            seq,
            action,
            width: size.map(|(w, _)| w),
            height: size.map(|(_, h)| h),
        };
        let text = serde_json::to_string(&cmd).map_err(|e| e.to_string())?;
        write(&folder.join(CONTROL), &text)
    }

    /// Reads the latest command written for the per-app host process.
    pub fn read_command(&self, id: &str) -> Option<HostCommand> {
        let text = fs::read_to_string(self.folder(id).ok()?.join(CONTROL)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Saves a snapshot of the current `page.html` (and `window.json` if present)
    /// into `history/` before an edit or rewrite. Keeps at most `MAX_HISTORY` versions.
    pub fn snapshot(&self, id: &str) -> Result<(), String> {
        let folder = self.folder(id)?;
        let Ok(page) = fs::read_to_string(folder.join(PAGE)) else {
            return Ok(());
        };
        let info = fs::read_to_string(folder.join(INFO)).ok();
        let history = folder.join(HISTORY);
        let existing = history_ids(&history);
        if let Some(&latest) = existing.last() {
            let same_page = fs::read_to_string(history.join(format!("{latest}.html")))
                .is_ok_and(|prev| prev == page);
            let same_info = match &info {
                Some(text) => fs::read_to_string(history.join(format!("{latest}.json")))
                    .is_ok_and(|prev| prev == *text),
                None => !history.join(format!("{latest}.json")).exists(),
            };
            if same_page && same_info {
                return Ok(());
            }
        }
        fs::create_dir_all(&history).map_err(|e| e.to_string())?;
        let next = existing.last().copied().unwrap_or(0) + 1;
        write(&history.join(format!("{next}.html")), &page)?;
        if let Some(info_text) = info {
            write(&history.join(format!("{next}.json")), &info_text)?;
        }
        let mut all = existing;
        all.push(next);
        if all.len() > MAX_HISTORY {
            for old in &all[..all.len() - MAX_HISTORY] {
                let _ = fs::remove_file(history.join(format!("{old}.html")));
                let _ = fs::remove_file(history.join(format!("{old}.json")));
            }
        }
        Ok(())
    }

    /// Whether at least one previous version is available to restore.
    pub fn has_previous(&self, id: &str) -> bool {
        self.folder(id)
            .is_ok_and(|folder| !history_ids(&folder.join(HISTORY)).is_empty())
    }

    /// Restores the most recent snapshot from `history/`, removing it from the stack.
    pub fn revert(&self, id: &str) -> Result<(), String> {
        let folder = self.folder(id)?;
        let history = folder.join(HISTORY);
        let latest = history_ids(&history)
            .into_iter()
            .next_back()
            .ok_or_else(|| format!("window `{id}` has no previous version to restore"))?;
        let snap_html = history.join(format!("{latest}.html"));
        let snap_info = history.join(format!("{latest}.json"));
        let page = read(&snap_html)?;
        write(&folder.join(PAGE), &page)?;
        if let Ok(info_text) = fs::read_to_string(&snap_info) {
            // Preserve the current open state while restoring design/title/size.
            let was_open = self.info(id).map(|i| i.open).unwrap_or(true);
            if let Ok(mut restored) = serde_json::from_str::<WindowInfo>(&info_text) {
                restored.open = was_open;
                self.save_info(id, &restored)?;
            } else {
                write(&folder.join(INFO), &info_text)?;
            }
        }
        let _ = fs::remove_file(snap_html);
        let _ = fs::remove_file(snap_info);
        Ok(())
    }
}

fn history_ids(history: &Path) -> Vec<u64> {
    let Ok(entries) = fs::read_dir(history) else {
        return Vec::new();
    };
    let mut ids: Vec<u64> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let stem = name.to_str()?.strip_suffix(".html")?;
            stem.parse::<u64>().ok()
        })
        .collect();
    ids.sort_unstable();
    ids
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| match e.kind() {
        ErrorKind::NotFound => "no such window".to_owned(),
        _ => e.to_string(),
    })
}

/// Writes a private temporary file, then renames it over the old one, so a
/// crash leaves either the old file or the new one, never half of it.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let temporary = path.with_extension("tmp");
    let result = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, path));
    result.map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> WindowStore {
        let root =
            std::env::temp_dir().join(format!("winny-windows-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        WindowStore::at(root)
    }

    fn info(open: bool) -> WindowInfo {
        WindowInfo {
            title: "Timer".into(),
            width: 320,
            height: 240,
            open,
            chrome: windows::WindowChrome::Integrated,
            floating: false,
            resizable: true,
        }
    }

    #[test]
    fn a_window_round_trips_and_lists() {
        let store = scratch("round");
        store.save_page("timer", "<p>hi</p>").unwrap();
        store.save_info("timer", &info(true)).unwrap();
        assert_eq!(store.page("timer").unwrap(), "<p>hi</p>");
        assert_eq!(store.list(), [("timer".to_owned(), info(true))]);
        store.set_open("timer", false).unwrap();
        assert!(!store.info("timer").unwrap().open);
        store.save_data("timer", r#"{"left":25}"#).unwrap();
        assert_eq!(store.data("timer").as_deref(), Some(r#"{"left":25}"#));
        store.delete("timer").unwrap();
        assert!(!store.exists("timer"));
        assert!(store.list().is_empty());
    }

    #[test]
    fn names_and_data_are_checked_before_any_write() {
        let store = scratch("checked");
        assert!(store.save_page("../escape", "x").is_err());
        assert!(store.save_data("missing", "{}").is_err());
        store.save_page("notes", "x").unwrap();
        assert!(store.save_data("notes", "{").is_err());
        assert_eq!(store.data("notes"), None);
    }

    #[test]
    fn bundle_and_host_commands_round_trip() {
        let store = scratch("bundle");
        let exe = std::env::current_exe().unwrap();
        let link = store.ensure_bundle("timer", "Focus Timer", &exe).unwrap();
        assert_eq!(fs::read_link(&link).unwrap(), exe);
        let plist = fs::read_to_string(
            link.parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("Info.plist"),
        )
        .unwrap();
        assert!(plist.contains("<string>Focus Timer</string>"));
        assert!(plist.contains("<string>com.winny.window.timer</string>"));

        store
            .send_command("timer", HostAction::Show, Some((400, 300)))
            .unwrap();
        let first = store.read_command("timer").unwrap();
        assert_eq!(first.action, HostAction::Show);
        assert_eq!((first.width, first.height), (Some(400), Some(300)));

        store.send_command("timer", HostAction::Hide, None).unwrap();
        let second = store.read_command("timer").unwrap();
        assert_eq!(second.action, HostAction::Hide);
        assert!(second.seq > first.seq);
    }

    #[test]
    fn snapshots_revert_in_lifo_order_and_cap_history() {
        let store = scratch("history");
        assert!(!store.has_previous("app"));
        assert!(store.revert("app").is_err());

        store.save_page("app", "<p>v1</p>").unwrap();
        store.save_info("app", &info(true)).unwrap();
        assert!(!store.has_previous("app"));

        store.snapshot("app").unwrap();
        store.save_page("app", "<p>v2</p>").unwrap();
        assert!(store.has_previous("app"));

        store.snapshot("app").unwrap();
        store.save_page("app", "<p>v3</p>").unwrap();

        store.revert("app").unwrap();
        assert_eq!(store.page("app").unwrap(), "<p>v2</p>");
        assert!(store.has_previous("app"));

        store.revert("app").unwrap();
        assert_eq!(store.page("app").unwrap(), "<p>v1</p>");
        assert!(!store.has_previous("app"));
    }
}
