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

/// Command sent from the main winny process to a per-app host process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostAction {
    Show,
    Focus,
    Reload,
    Hide,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCommand {
    pub seq: u64,
    pub action: HostAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

/// Bundle identifier for a created app's lightweight `.app` host wrapper.
pub fn bundle_id(id: &str) -> String {
    format!("com.winny.window.{id}")
}

/// Generates the `Info.plist` for a created app's `.app` bundle so macOS gives
/// it its own Dock icon and displays its title in the Dock and Cmd+Tab.
pub fn info_plist(id: &str, title: &str) -> String {
    let display = if title.trim().is_empty() {
        id
    } else {
        title.trim()
    };
    let name = escape_xml(display);
    let bid = escape_xml(&bundle_id(id));
    let wid = escape_xml(id);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>{name}</string>
    <key>CFBundleDisplayName</key>
    <string>{name}</string>
    <key>CFBundleIdentifier</key>
    <string>{bid}</string>
    <key>CFBundleExecutable</key>
    <string>winny-app</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>WinnyWindowId</key>
    <string>{wid}</string>
</dict>
</plist>
"#
    )
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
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

/// The script that gives the page its saved data, a way to save more,
/// on-the-fly Dock icon rendering, and default window dragging on non-interactive areas.
/// The data is a JSON value inside a script, never inside the page's HTML,
/// so no stored text can break out of it.
pub fn bridge(data: Option<&str>) -> String {
    let data = data
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .unwrap_or(serde_json::Value::Null);
    format!(
        "(() => {{\
           const postIcon = (canvas) => {{\
             try {{\
               const png = canvas.toDataURL('image/png');\
               const prefix = 'data:image/png;base64,';\
               if (png.startsWith(prefix)) {{\
                 window.webkit.messageHandlers.winnyIcon.postMessage(png.slice(prefix.length));\
               }}\
             }} catch (_) {{}}\
           }};\
           const clipSquircle = (ctx, x, y, w, h, r) => {{\
             ctx.beginPath();\
             ctx.moveTo(x + r, y);\
             ctx.arcTo(x + w, y, x + w, y + h, r);\
             ctx.arcTo(x + w, y + h, x, y + h, r);\
             ctx.arcTo(x, y + h, x, y, r);\
             ctx.arcTo(x, y, x + w, y, r);\
             ctx.closePath();\
             ctx.clip();\
           }};\
           const renderFallbackIcon = () => {{\
             const c = document.createElement('canvas');\
             c.width = 512; c.height = 512;\
             const ctx = c.getContext('2d');\
             if (!ctx) return;\
             const pad = 44, size = 424, rad = 96;\
             ctx.save();\
             clipSquircle(ctx, pad, pad, size, size, rad);\
             const bodyStyle = document.body ? getComputedStyle(document.body) : null;\
             const bg = bodyStyle && bodyStyle.backgroundColor && bodyStyle.backgroundColor !== 'rgba(0, 0, 0, 0)'\
               ? bodyStyle.backgroundColor : '#1c1c1e';\
             const fg = bodyStyle && bodyStyle.color ? bodyStyle.color : '#ffffff';\
             ctx.fillStyle = bg;\
             ctx.fillRect(pad, pad, size, size);\
             const g = ctx.createLinearGradient(0, pad, 0, pad + size);\
             g.addColorStop(0, 'rgba(255,255,255,0.16)');\
             g.addColorStop(1, 'rgba(0,0,0,0.18)');\
             ctx.fillStyle = g;\
             ctx.fillRect(pad, pad, size, size);\
             const title = (document.title || 'A').trim();\
             const glyphs = Array.from(title);\
             const label = glyphs.length ? glyphs[0].toUpperCase() : 'A';\
             ctx.fillStyle = fg;\
             ctx.font = '600 220px -apple-system, system-ui, sans-serif';\
             ctx.textAlign = 'center';\
             ctx.textBaseline = 'middle';\
             ctx.fillText(label, 256, 268);\
             ctx.restore();\
             postIcon(c);\
           }};\
           const renderIconSource = (src) => {{\
             if (typeof src !== 'string' || !src.trim()) {{ renderFallbackIcon(); return; }}\
             let href = src.trim();\
             if (href.startsWith('<svg')) {{\
               href = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(href);\
             }}\
             if (!href.startsWith('data:image/')) {{ renderFallbackIcon(); return; }}\
             const img = new Image();\
             img.onload = () => {{\
               const c = document.createElement('canvas');\
               c.width = 512; c.height = 512;\
               const ctx = c.getContext('2d');\
               if (!ctx) return;\
               const pad = 44, size = 424, rad = 96;\
               ctx.save();\
               clipSquircle(ctx, pad, pad, size, size, rad);\
               ctx.drawImage(img, pad, pad, size, size);\
               ctx.restore();\
               postIcon(c);\
             }};\
             img.onerror = renderFallbackIcon;\
             img.src = href;\
           }};\
           let lastHref = null;\
           const syncIcon = () => {{\
             const link = document.querySelector('link[rel~=\"icon\"]');\
             const href = link ? (link.getAttribute('href') || '') : '';\
             if (href === lastHref) return;\
             lastHref = href;\
             if (href) renderIconSource(href); else renderFallbackIcon();\
           }};\
           window.winny = Object.freeze({{ data: {data}, \
             save(value) {{ window.webkit.messageHandlers.winny.postMessage(JSON.stringify(value)); }}, \
             close() {{ window.webkit.messageHandlers.winnyClose.postMessage(null); }}, \
             setIcon(src) {{ lastHref = '__custom__'; renderIconSource(src); }} }});\
           const startIconSync = () => {{\
             syncIcon();\
             if (document.head) {{\
               new MutationObserver(syncIcon).observe(document.head, {{ childList: true, subtree: true, attributes: true, attributeFilter: ['href', 'rel'] }});\
             }}\
           }};\
           if (document.readyState === 'loading') {{\
             document.addEventListener('DOMContentLoaded', startIconSync, {{ once: true }});\
           }} else {{\
             startIconSync();\
           }}\
           const INTERACTIVE = 'button,a,input,textarea,select,option,label,summary,canvas,video,audio,\
             [contenteditable],[role=button],[role=slider],[role=textbox],[role=checkbox],[role=radio],\
             [role=switch],[role=tab],[role=menuitem],[draggable=true],[data-no-drag]';\
           const BLOCKED_CURSORS = new Set(['pointer','text','grab','grabbing','move','ew-resize',\
             'ns-resize','nesw-resize','nwse-resize','col-resize','row-resize','all-scroll','crosshair']);\
           const canDrag = (target) => {{\
             let el = target instanceof Element ? target : target && target.parentElement;\
             while (el) {{\
               if (el.matches(INTERACTIVE) || typeof el.onclick === 'function') return false;\
               const style = getComputedStyle(el);\
               const region = style.getPropertyValue('-webkit-app-region').trim();\
               if (region === 'no-drag') return false;\
               if (region === 'drag' || el.hasAttribute('data-winny-drag')) return true;\
               if (BLOCKED_CURSORS.has(style.cursor)) return false;\
               el = el.parentElement;\
             }}\
             return true;\
           }};\
           let origin = null;\
           document.addEventListener('mousedown', (e) => {{\
             if (e.button !== 0 || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;\
             if (!canDrag(e.target)) return;\
             origin = {{ x: e.screenX, y: e.screenY }};\
           }}, false);\
           document.addEventListener('mousemove', (e) => {{\
             if (!origin) return;\
             if ((e.buttons & 1) === 0) {{ origin = null; return; }}\
             if (Math.hypot(e.screenX - origin.x, e.screenY - origin.y) < 3) return;\
             origin = null;\
             const sel = window.getSelection();\
             if (sel) sel.removeAllRanges();\
             window.webkit.messageHandlers.winnyDrag.postMessage(null);\
           }}, false);\
           const reset = () => {{ origin = null; }};\
           document.addEventListener('mouseup', reset, false);\
           window.addEventListener('blur', reset, false);\
         }})();"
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
        assert!(script.contains("winnyDrag"));
        assert!(script.contains("winnyIcon"));
        assert!(script.contains("setIcon"));
        assert!(bridge(Some("not json")).contains("data: null"));
        assert!(check_data(r#"{"a":1}"#).is_ok());
        assert!(check_data("{").is_err());
        assert!(check_data(&format!("\"{}\"", "x".repeat(MAX_DATA))).is_err());
    }

    #[test]
    fn info_plist_escapes_title_and_sets_window_id() {
        let plist = info_plist("pomodoro-timer", "Tom & <Jerry>");
        assert!(plist.contains("<string>Tom &amp; &lt;Jerry&gt;</string>"));
        assert!(plist.contains("<string>com.winny.window.pomodoro-timer</string>"));
        assert!(plist.contains("<string>pomodoro-timer</string>"));
    }

    #[test]
    fn sizes_and_titles_stay_bounded() {
        assert_eq!(clamp_side(10), MIN_SIDE);
        assert_eq!(clamp_side(u64::MAX), MAX_SIDE);
        assert_eq!(clean_title(" Timer\n "), "Timer");
    }
}
