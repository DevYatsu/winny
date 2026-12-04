//! Windows the user asks the model to build: a page of HTML that winny keeps
//! and shows in a window of its own.
//!
//! Nothing here touches the disk or the screen. The page is locked down so it
//! can reach nothing outside itself: no network, no navigation, no forms.

pub mod store;
#[cfg(target_os = "macos")]
pub mod webview;

use serde::{Deserialize, Serialize};

/// Longest page the model may write, in characters.
pub const MAX_PAGE: usize = 200_000;
/// Longest data a page may keep between launches, in bytes.
pub const MAX_DATA: usize = 256 * 1024;
const MAX_ID: usize = 40;
const MAX_TITLE: usize = 60;
pub const MIN_SIDE: u32 = 200;
pub const MAX_SIDE: u32 = 1600;

/// Blocks every load except the page's own inline code, styles and data URIs.
/// It comes first, so nothing the model wrote can run before it applies, and
/// a second policy in the page can only narrow it further.
const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; \
    style-src 'unsafe-inline'; img-src data:; font-src data:; media-src data:; \
    form-action 'none'; base-uri 'none'";

/// Window frame style chosen by the model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowChrome {
    /// Full-size content behind transparent traffic lights (default).
    #[default]
    Integrated,
    /// No title bar or traffic lights: a compact, draggable widget card.
    Borderless,
    /// Classic macOS title bar above the page.
    Standard,
}

impl WindowChrome {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "integrated" => Some(Self::Integrated),
            "borderless" => Some(Self::Borderless),
            "standard" => Some(Self::Standard),
            _ => None,
        }
    }

    /// Top inset in pixels to clear the traffic-light buttons.
    pub fn top_inset(self) -> u32 {
        match self {
            Self::Integrated => 28,
            Self::Borderless | Self::Standard => 0,
        }
    }
}

fn default_true() -> bool {
    true
}

/// What winny remembers about a window besides its page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// Shown at the last launch: it opens again at the next.
    pub open: bool,
    #[serde(default)]
    pub chrome: WindowChrome,
    #[serde(default)]
    pub floating: bool,
    #[serde(default = "default_true")]
    pub resizable: bool,
}

/// Checks a window name. It becomes a folder name, so only lowercase
/// letters, digits and dashes are allowed.
pub fn check_id(id: &str) -> Result<(), String> {
    let fine = !id.is_empty()
        && id.len() <= MAX_ID
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if fine {
        Ok(())
    } else {
        Err(format!(
            "`{id}` is not a valid window name: use 1 to {MAX_ID} lowercase letters, digits \
             and dashes, such as `pomodoro-timer`"
        ))
    }
}

/// One line, bounded.
pub fn clean_title(title: &str) -> String {
    let line: String = title
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE)
        .collect();
    line.trim().to_owned()
}

pub fn clamp_side(side: u64) -> u32 {
    u32::try_from(side)
        .unwrap_or(MAX_SIDE)
        .clamp(MIN_SIDE, MAX_SIDE)
}

/// Replaces the one occurrence of `find`. Zero or several occurrences are an
/// error, so an edit never lands somewhere the model did not mean.
pub fn apply_edit(page: &str, find: &str, replace: &str) -> Result<String, String> {
    if find.is_empty() {
        return Err("`find` is empty".into());
    }
    match page.matches(find).count() {
        1 => Ok(page.replacen(find, replace, 1)),
        0 => Err("`find` does not occur in the page: read it again with read_window".into()),
        n => Err(format!(
            "`find` occurs {n} times: include more of the surrounding text"
        )),
    }
}

/// The document a window loads: the policy first, then the top-inset variable,
/// then the page as written. Borderless windows also get an unobtrusive
/// hover-only close pill in the top-right corner.
pub fn document(page: &str, chrome: WindowChrome) -> String {
    let body = strip_doctype(page);
    let inset = chrome.top_inset();
    let close_pill = if chrome == WindowChrome::Borderless {
        "<style>#__winny_close{position:fixed;top:6px;right:6px;z-index:2147483647;\
         width:20px;height:20px;border:none;border-radius:50%;padding:0;\
         background:rgba(128,128,128,.28);color:rgba(255,255,255,.9);font:13px/20px system-ui;\
         cursor:pointer;opacity:0;transition:opacity .15s;-webkit-app-region:no-drag;}\
         #__winny_close:hover,#__winny_close:focus-visible{opacity:1;}</style>\
         <button id=\"__winny_close\" type=\"button\" aria-label=\"Close\" title=\"Close (⌘W)\" \
         onclick=\"window.winny.close()\">×</button>"
    } else {
        ""
    };
    format!(
        "<!DOCTYPE html><meta http-equiv=\"Content-Security-Policy\" content=\"{POLICY}\">\
         <meta name=\"color-scheme\" content=\"light dark\">\
         <style>:root{{--winny-top-inset:{inset}px;}}</style>{close_pill}{body}"
    )
}

/// A doctype after the policy would be ignored, so a leading one is dropped:
/// the document already has its own.
fn strip_doctype(page: &str) -> &str {
    let trimmed = page.trim_start();
    let is_doctype = trimmed
        .get(..9)
        .is_some_and(|start| start.eq_ignore_ascii_case("<!doctype"));
    if !is_doctype {
        return page;
    }
    trimmed.find('>').map_or(page, |end| &trimmed[end + 1..])
}

/// The script that gives the page its saved data and a way to save more.
/// The data is a JSON value inside a script, never inside the page's HTML,
/// so no stored text can break out of it.
pub fn bridge(data: Option<&str>) -> String {
    let data = data
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .unwrap_or(serde_json::Value::Null);
    format!(
        "window.winny = Object.freeze({{ data: {data}, \
         save(value) {{ window.webkit.messageHandlers.winny.postMessage(JSON.stringify(value)); }}, \
         close() {{ window.webkit.messageHandlers.winnyClose.postMessage(null); }} }});"
    )
}

/// Checks data a page sent to keep: valid JSON within the size limit.
pub fn check_data(text: &str) -> Result<(), String> {
    if text.len() > MAX_DATA {
        return Err(format!("data over {MAX_DATA} bytes"));
    }
    serde_json::from_str::<serde_json::Value>(text)
        .map(|_| ())
        .map_err(|e| format!("data is not JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_leave_their_folder() {
        assert!(check_id("pomodoro-timer").is_ok());
        assert!(check_id("notes2").is_ok());
        for bad in [
            "",
            "../x",
            "a/b",
            "Timer",
            "-x",
            ".",
            "a b",
            &"x".repeat(41),
        ] {
            assert!(check_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn edits_apply_only_to_one_exact_place() {
        let page = "<p>a</p><p>b</p><p>a</p>";
        assert_eq!(
            apply_edit(page, "<p>b</p>", "<p>c</p>").unwrap(),
            "<p>a</p><p>c</p><p>a</p>"
        );
        assert!(apply_edit(page, "<p>a</p>", "x").is_err());
        assert!(apply_edit(page, "<p>z</p>", "x").is_err());
        assert!(apply_edit(page, "", "x").is_err());
    }

    #[test]
    fn the_policy_comes_before_anything_the_model_wrote() {
        let doc = document(
            "<!doctype html>\n<html><body>hi</body></html>",
            WindowChrome::Integrated,
        );
        assert!(doc.starts_with("<!DOCTYPE html><meta http-equiv=\"Content-Security-Policy\""));
        assert!(doc.contains("--winny-top-inset:28px;"));
        assert!(doc.ends_with("\n<html><body>hi</body></html>"));
        assert_eq!(doc.matches("<!").count(), 1);
        let borderless = document("<p>hi</p>", WindowChrome::Borderless);
        assert!(borderless.contains("--winny-top-inset:0px;"));
        assert!(borderless.ends_with("<p>hi</p>"));
    }

    #[test]
    fn old_window_json_deserializes_with_defaults() {
        let legacy = r#"{"title":"Timer","width":320,"height":240,"open":true}"#;
        let info: WindowInfo = serde_json::from_str(legacy).unwrap();
        assert_eq!(info.chrome, WindowChrome::Integrated);
        assert!(!info.floating);
        assert!(info.resizable);
    }

    #[test]
    fn stored_data_cannot_escape_the_bridge() {
        let script = bridge(Some(r#"{"note":"</script><script>alert(1)"}"#));
        assert!(script.contains(r#""note":"</script><script>alert(1)""#));
        assert!(bridge(Some("not json")).contains("data: null"));
        assert!(check_data(r#"{"a":1}"#).is_ok());
        assert!(check_data("{").is_err());
        assert!(check_data(&format!("\"{}\"", "x".repeat(MAX_DATA))).is_err());
    }

    #[test]
    fn sizes_and_titles_stay_bounded() {
        assert_eq!(clamp_side(10), MIN_SIDE);
        assert_eq!(clamp_side(u64::MAX), MAX_SIDE);
        assert_eq!(clean_title(" Timer\n "), "Timer");
    }
}
