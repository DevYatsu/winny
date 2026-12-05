//! Window positioning and sizing via macOS Accessibility (`AXUIElement`).
//!
//! Targets the frontmost application's focused window, or a named running app's
//! focused window. Pure geometry helpers are separated for unit testing.

use std::ffi::c_void;
use std::time::Duration;

use dispatch2::run_on_main;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplicationActivationPolicy, NSScreen, NSWorkspace};
use serde_json::{Value, json};

use super::{Declaration, Permission, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

const UTF8: u32 = 0x0800_0100;
const AX_VALUE_CGPOINT: i32 = 1;
const AX_VALUE_CGSIZE: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct CGSize {
    width: f64,
    height: f64,
}

/// A rectangle in Quartz/AX top-left coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn center(self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    fn contains(self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
    fn AXUIElementCopyAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *mut *const c_void,
    ) -> i32;
    fn AXUIElementSetAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *const c_void,
    ) -> i32;
    fn AXValueCreate(the_type: i32, value_ptr: *const c_void) -> *const c_void;
    fn AXValueGetValue(value: *const c_void, the_type: i32, value_ptr: *mut c_void) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: *const c_void;
    static kCFBooleanFalse: *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: *const c_void) -> bool;
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external: bool,
    ) -> *const c_void;
    fn CFStringGetLength(the_string: *const c_void) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut u8,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
}

/// Owns a CoreFoundation / AXUIElement reference and releases it on drop.
struct CfRef(*const c_void);

impl CfRef {
    fn new(ptr: *const c_void) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr))
    }

    fn as_ptr(&self) -> *const c_void {
        self.0
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a non-null owned CF object.
        unsafe { CFRelease(self.0) };
    }
}

fn cf_string(text: &str) -> Option<CfRef> {
    // SAFETY: `text` bytes are valid for the duration of the call.
    let ptr = unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            text.as_ptr(),
            text.len() as isize,
            UTF8,
            false,
        )
    };
    CfRef::new(ptr)
}

pub(crate) fn cf_string_to_rust(ptr: *const c_void) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` is non-null; we verify its CF type before reading.
    unsafe {
        if CFGetTypeID(ptr) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(ptr);
        let max_bytes = CFStringGetMaximumSizeForEncoding(len, UTF8) + 1;
        if max_bytes <= 0 {
            return None;
        }
        let mut buf = vec![0u8; max_bytes as usize];
        if !CFStringGetCString(ptr, buf.as_mut_ptr(), max_bytes, UTF8) {
            return None;
        }
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Some(String::from_utf8_lossy(&buf[..nul]).into_owned())
    }
}

fn ax_copy_attr(element: &CfRef, attr: &str) -> Option<CfRef> {
    let key = cf_string(attr)?;
    let mut out: *const c_void = std::ptr::null();
    // SAFETY: `element` and `key` are valid CF objects; `out` receives a +1 ref on success.
    let err = unsafe { AXUIElementCopyAttributeValue(element.as_ptr(), key.as_ptr(), &mut out) };
    if err == 0 { CfRef::new(out) } else { None }
}

fn ax_set_attr(element: &CfRef, attr: &str, value: *const c_void) -> Result<(), i32> {
    let key = cf_string(attr).ok_or(-1)?;
    // SAFETY: `element`, `key`, and `value` are valid CF objects.
    let err = unsafe { AXUIElementSetAttributeValue(element.as_ptr(), key.as_ptr(), value) };
    if err == 0 { Ok(()) } else { Err(err) }
}

fn focused_window(pid: i32) -> Option<CfRef> {
    // SAFETY: `AXUIElementCreateApplication` returns a +1 CF reference.
    let app = CfRef::new(unsafe { AXUIElementCreateApplication(pid) })?;
    ax_copy_attr(&app, "AXFocusedWindow").or_else(|| ax_copy_attr(&app, "AXMainWindow"))
}

/// Reads the focused window's title for `pid`, if Accessibility is granted.
pub(crate) fn focused_window_title(pid: i32) -> Option<String> {
    // SAFETY: `AXIsProcessTrusted` has no preconditions.
    if !unsafe { AXIsProcessTrusted() } {
        return None;
    }
    let window = focused_window(pid)?;
    let title = ax_copy_attr(&window, "AXTitle")?;
    cf_string_to_rust(title.as_ptr())
}

fn get_window_rect(window: &CfRef) -> Option<Rect> {
    let pos_ref = ax_copy_attr(window, "AXPosition")?;
    let size_ref = ax_copy_attr(window, "AXSize")?;
    let mut point = CGPoint { x: 0.0, y: 0.0 };
    let mut size = CGSize {
        width: 0.0,
        height: 0.0,
    };
    // SAFETY: `point` and `size` match the requested AXValue types.
    let ok = unsafe {
        AXValueGetValue(pos_ref.as_ptr(), AX_VALUE_CGPOINT, (&raw mut point).cast())
            && AXValueGetValue(size_ref.as_ptr(), AX_VALUE_CGSIZE, (&raw mut size).cast())
    };
    ok.then_some(Rect {
        x: point.x,
        y: point.y,
        w: size.width,
        h: size.height,
    })
}

fn set_window_rect(window: &CfRef, rect: Rect) -> Result<(), String> {
    let point = CGPoint {
        x: rect.x.round(),
        y: rect.y.round(),
    };
    let size = CGSize {
        width: rect.w.round().max(100.0),
        height: rect.h.round().max(100.0),
    };
    // SAFETY: `point` and `size` match the requested AXValue types.
    let pos_val = CfRef::new(unsafe { AXValueCreate(AX_VALUE_CGPOINT, (&raw const point).cast()) })
        .ok_or("failed to create AXPosition value")?;
    let size_val = CfRef::new(unsafe { AXValueCreate(AX_VALUE_CGSIZE, (&raw const size).cast()) })
        .ok_or("failed to create AXSize value")?;

    // Set position, then size, then position again so cross-display moves
    // respect the target screen's bounds.
    ax_set_attr(window, "AXPosition", pos_val.as_ptr())
        .map_err(|e| format!("could not move window (AX error {e})"))?;
    ax_set_attr(window, "AXSize", size_val.as_ptr())
        .map_err(|e| format!("could not resize window (AX error {e})"))?;
    let _ = ax_set_attr(window, "AXPosition", pos_val.as_ptr());
    Ok(())
}

/// Converts Cocoa `visibleFrame` (bottom-left origin, Y up) into AX coordinates
/// (top-left of primary screen, Y down).
fn cocoa_to_ax(x: f64, y: f64, w: f64, h: f64, primary_height: f64) -> Rect {
    Rect {
        x,
        y: primary_height - (y + h),
        w,
        h,
    }
}

/// Computes the target window rectangle for a layout action.
fn compute_frame(action: &str, screen: Rect, current: Rect) -> Option<Rect> {
    let half_w = (screen.w / 2.0).floor();
    let half_h = (screen.h / 2.0).floor();
    match action {
        "left" => Some(Rect {
            x: screen.x,
            y: screen.y,
            w: half_w,
            h: screen.h,
        }),
        "right" => Some(Rect {
            x: screen.x + half_w,
            y: screen.y,
            w: screen.w - half_w,
            h: screen.h,
        }),
        "top" => Some(Rect {
            x: screen.x,
            y: screen.y,
            w: screen.w,
            h: half_h,
        }),
        "bottom" => Some(Rect {
            x: screen.x,
            y: screen.y + half_h,
            w: screen.w,
            h: screen.h - half_h,
        }),
        "maximize" => Some(screen),
        "center" => {
            let w = current.w.min(screen.w);
            let h = current.h.min(screen.h);
            Some(Rect {
                x: screen.x + (screen.w - w) / 2.0,
                y: screen.y + (screen.h - h) / 2.0,
                w,
                h,
            })
        }
        _ => None,
    }
}

/// Places `current` proportionally onto `next` screen, clamped to `next`'s bounds.
fn move_to_screen(current: Rect, from: Rect, to: Rect) -> Rect {
    let w = current.w.min(to.w);
    let h = current.h.min(to.h);
    let rel_x = if from.w > 0.0 {
        ((current.x - from.x) / from.w).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let rel_y = if from.h > 0.0 {
        ((current.y - from.y) / from.h).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let x = (to.x + rel_x * to.w).min(to.x + to.w - w).max(to.x);
    let y = (to.y + rel_y * to.h).min(to.y + to.h - h).max(to.y);
    Rect { x, y, w, h }
}

fn simplify(name: &str) -> String {
    name.trim_end_matches(".app")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect()
}

fn target_pid_and_name(app_name: Option<&str>) -> Option<(i32, String)> {
    let workspace = NSWorkspace::sharedWorkspace();
    if let Some(wanted) = app_name.map(str::trim).filter(|s| !s.is_empty()) {
        let wanted = simplify(wanted);
        let running = workspace.runningApplications();
        let best = running
            .iter()
            .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
            .filter_map(|app| {
                let name = app.localizedName()?.to_string();
                let simple = simplify(&name);
                let rank = if simple == wanted {
                    0
                } else if simple.starts_with(&wanted) {
                    1
                } else if simple.contains(&wanted) {
                    2
                } else {
                    return None;
                };
                Some((rank, name.len(), app.processIdentifier(), name))
            })
            .min_by_key(|(r, len, _, _)| (*r, *len))?;
        Some((best.2, best.3))
    } else {
        let front = workspace.frontmostApplication()?;
        let name = front
            .localizedName()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "Frontmost app".into());
        Some((front.processIdentifier(), name))
    }
}

fn screen_rects(mtm: MainThreadMarker) -> Vec<Rect> {
    let screens = NSScreen::screens(mtm);
    let Some(primary) = screens.firstObject() else {
        return Vec::new();
    };
    let primary_height = primary.frame().size.height;
    screens
        .iter()
        .map(|s| {
            let vf = s.visibleFrame();
            cocoa_to_ax(
                vf.origin.x,
                vf.origin.y,
                vf.size.width,
                vf.size.height,
                primary_height,
            )
        })
        .collect()
}

/// Manages macOS window position, size, minimize, fullscreen, and display.
pub struct ManageWindow;

impl Tool for ManageWindow {
    fn name(&self) -> &'static str {
        "manage_window"
    }

    fn description(&self) -> &'static str {
        "Move, resize, snap, center, minimize, fullscreen, or move to the next screen the \
         frontmost window (or a named running app's window)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "left",
                        "right",
                        "top",
                        "bottom",
                        "maximize",
                        "center",
                        "minimize",
                        "next_screen",
                        "fullscreen"
                    ]
                },
                "app": {
                    "type": "string",
                    "maxLength": 80,
                    "description": "Optional running app name; defaults to the frontmost app"
                }
            },
            "required": ["action"]
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Write,
            permissions: &[Permission::Accessibility],
            timeout: Duration::from_secs(10),
            output_cap: 512,
            always_needs_approval: false,
            reads_untrusted: false,
        }
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let action = arguments["action"].as_str().unwrap_or_default();
        let app = arguments["app"].as_str().unwrap_or_default();
        Preview {
            title: format!("Window: {}", action.replace('_', " ")),
            input: app.into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let action = arguments["action"].as_str().unwrap_or_default().to_owned();
            let app_arg = arguments["app"].as_str().map(str::to_owned);

            run_on_main(move |mtm| {
                // SAFETY: `AXIsProcessTrusted` has no preconditions.
                if !unsafe { AXIsProcessTrusted() } {
                    return ToolResult::error(
                        "accessibility_denied",
                        "winny needs Accessibility permission to move windows. Tell the user to \
                         enable it in System Settings, Privacy & Security, Accessibility.",
                    );
                }

                let Some((pid, app_name)) = target_pid_and_name(app_arg.as_deref()) else {
                    return ToolResult::error(
                        "app_not_found",
                        "Could not find a running application with that name.",
                    );
                };

                let Some(window) = focused_window(pid) else {
                    return ToolResult::error(
                        "no_window",
                        format!("{app_name} has no active window to manage."),
                    );
                };

                if action == "minimize" {
                    // SAFETY: `kCFBooleanTrue` is a valid global CFBoolean.
                    return match ax_set_attr(&window, "AXMinimized", unsafe { kCFBooleanTrue }) {
                        Ok(()) => ToolResult::ok(format!("Minimized {app_name}.")),
                        Err(e) => ToolResult::error(
                            "window_failed",
                            format!("Could not minimize {app_name} (AX error {e})."),
                        ),
                    };
                }

                if action == "fullscreen" {
                    let is_full = ax_copy_attr(&window, "AXFullScreen")
                        .map(|v| unsafe {
                            CFGetTypeID(v.as_ptr()) == CFBooleanGetTypeID()
                                && CFBooleanGetValue(v.as_ptr())
                        })
                        .unwrap_or(false);
                    // SAFETY: `kCFBooleanTrue` and `kCFBooleanFalse` are valid global CFBooleans.
                    let next = unsafe {
                        if is_full {
                            kCFBooleanFalse
                        } else {
                            kCFBooleanTrue
                        }
                    };
                    return match ax_set_attr(&window, "AXFullScreen", next) {
                        Ok(()) => ToolResult::ok(format!(
                            "{} fullscreen for {app_name}.",
                            if is_full { "Exited" } else { "Entered" }
                        )),
                        Err(e) => ToolResult::error(
                            "window_failed",
                            format!("Could not toggle fullscreen for {app_name} (AX error {e})."),
                        ),
                    };
                }

                let screens = screen_rects(mtm);
                let Some(current) = get_window_rect(&window) else {
                    return ToolResult::error(
                        "window_failed",
                        format!("Could not read the window frame for {app_name}."),
                    );
                };
                if screens.is_empty() {
                    return ToolResult::error("no_screen", "No display is available.");
                }

                let (cx, cy) = current.center();
                let current_idx = screens.iter().position(|s| s.contains(cx, cy)).unwrap_or(0);

                let target = if action == "next_screen" {
                    if screens.len() < 2 {
                        return ToolResult::error(
                            "single_screen",
                            "Only one display is connected.",
                        );
                    }
                    let next_idx = (current_idx + 1) % screens.len();
                    move_to_screen(current, screens[current_idx], screens[next_idx])
                } else {
                    let Some(rect) = compute_frame(&action, screens[current_idx], current) else {
                        return ToolResult::error("invalid_arguments", "unknown action");
                    };
                    rect
                };

                match set_window_rect(&window, target) {
                    Ok(()) => ToolResult::ok(format!("Moved {app_name} ({action}).")),
                    Err(e) => ToolResult::error("window_failed", e),
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema;

    #[test]
    fn cocoa_coordinates_convert_to_ax_top_left() {
        // Primary screen 1440x900, visible frame has 25px menu bar at top and 75px dock at bottom.
        let ax = cocoa_to_ax(0.0, 75.0, 1440.0, 800.0, 900.0);
        assert_eq!(
            ax,
            Rect {
                x: 0.0,
                y: 25.0,
                w: 1440.0,
                h: 800.0
            }
        );
    }

    #[test]
    fn snap_and_center_compute_expected_frames() {
        let screen = Rect {
            x: 0.0,
            y: 25.0,
            w: 1440.0,
            h: 800.0,
        };
        let win = Rect {
            x: 100.0,
            y: 100.0,
            w: 600.0,
            h: 400.0,
        };
        assert_eq!(
            compute_frame("left", screen, win),
            Some(Rect {
                x: 0.0,
                y: 25.0,
                w: 720.0,
                h: 800.0
            })
        );
        assert_eq!(
            compute_frame("right", screen, win),
            Some(Rect {
                x: 720.0,
                y: 25.0,
                w: 720.0,
                h: 800.0
            })
        );
        assert_eq!(
            compute_frame("center", screen, win),
            Some(Rect {
                x: 420.0,
                y: 225.0,
                w: 600.0,
                h: 400.0
            })
        );
        assert_eq!(compute_frame("maximize", screen, win), Some(screen));
    }

    #[test]
    fn moving_to_smaller_screen_clamps_size_and_position() {
        let big = Rect {
            x: 0.0,
            y: 0.0,
            w: 2560.0,
            h: 1440.0,
        };
        let small = Rect {
            x: 2560.0,
            y: 0.0,
            w: 1440.0,
            h: 900.0,
        };
        let win = Rect {
            x: 2000.0,
            y: 1000.0,
            w: 1600.0,
            h: 1000.0,
        };
        let moved = move_to_screen(win, big, small);
        assert_eq!(moved.w, 1440.0);
        assert_eq!(moved.h, 900.0);
        assert!(moved.x >= small.x && moved.x + moved.w <= small.x + small.w);
        assert!(moved.y >= small.y && moved.y + moved.h <= small.y + small.h);
    }

    #[test]
    fn schema_accepts_listed_actions_only() {
        let s = ManageWindow.parameters_schema();
        assert!(schema::validate(&s, &json!({"action": "left"})).is_ok());
        assert!(schema::validate(&s, &json!({"action": "right", "app": "Safari"})).is_ok());
        assert!(schema::validate(&s, &json!({"action": "close"})).is_err());
    }
}
