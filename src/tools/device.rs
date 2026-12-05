//! Hardware and device controls: display brightness, audio output routing, and Wi-Fi.
//!
//! Uses native macOS frameworks (`CoreAudio`, `DisplayServices`) and `/usr/sbin/networksetup`
//! with fixed actions and no shell interpolation.

use std::ffi::{CString, c_void};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

use super::window_mgmt::cf_string_to_rust;
use super::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

#[repr(C)]
struct AudioAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const AudioAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const AudioAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        object: u32,
        address: *const AudioAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> i32;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
}

const fn fourcc(name: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*name)
}

const AUDIO_SYSTEM: u32 = 1;
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
const SCOPE_OUTPUT: u32 = fourcc(b"outp");
const BRIGHTNESS_STEP: f32 = 0.1;

fn property_size(object: u32, selector: &[u8; 4], scope: u32) -> u32 {
    let address = AudioAddress {
        selector: fourcc(selector),
        scope,
        element: 0,
    };
    let mut size = 0u32;
    // SAFETY: only writes to `size`.
    unsafe { AudioObjectGetPropertyDataSize(object, &address, 0, std::ptr::null(), &mut size) };
    size
}

fn audio_device_ids() -> Vec<u32> {
    let mut size = property_size(AUDIO_SYSTEM, b"dev#", SCOPE_GLOBAL);
    if size == 0 {
        return Vec::new();
    }
    let mut ids = vec![0u32; size as usize / 4];
    let address = AudioAddress {
        selector: fourcc(b"dev#"),
        scope: SCOPE_GLOBAL,
        element: 0,
    };
    // SAFETY: `ids` has capacity for `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            AUDIO_SYSTEM,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            ids.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids.truncate(size as usize / 4);
    ids
}

fn default_output_device() -> Option<u32> {
    let address = AudioAddress {
        selector: fourcc(b"dOut"),
        scope: SCOPE_GLOBAL,
        element: 0,
    };
    let mut device = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `device` has room for 4 bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            AUDIO_SYSTEM,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&raw mut device).cast(),
        )
    };
    (status == 0).then_some(device)
}

fn set_default_output_device(device: u32) -> Result<(), i32> {
    let address = AudioAddress {
        selector: fourcc(b"dOut"),
        scope: SCOPE_GLOBAL,
        element: 0,
    };
    // SAFETY: `device` is a 4-byte `AudioDeviceID`.
    let status = unsafe {
        AudioObjectSetPropertyData(
            AUDIO_SYSTEM,
            &address,
            0,
            std::ptr::null(),
            size_of::<u32>() as u32,
            (&raw const device).cast(),
        )
    };
    if status == 0 { Ok(()) } else { Err(status) }
}

fn device_name(device: u32) -> Option<String> {
    let address = AudioAddress {
        selector: fourcc(b"lnam"),
        scope: SCOPE_GLOBAL,
        element: 0,
    };
    let mut cf_str: *const c_void = std::ptr::null();
    let mut size = size_of::<*const c_void>() as u32;
    // SAFETY: `cf_str` receives a +1 CFStringRef on success.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&raw mut cf_str).cast(),
        )
    };
    if status != 0 || cf_str.is_null() {
        return None;
    }
    let name = cf_string_to_rust(cf_str);
    // SAFETY: `cf_str` is non-null and owned by us.
    unsafe { CFRelease(cf_str) };
    name
}

fn list_audio_outputs() -> Vec<(u32, String)> {
    audio_device_ids()
        .into_iter()
        .filter(|&id| property_size(id, b"stm#", SCOPE_OUTPUT) > 0)
        .filter_map(|id| Some((id, device_name(id)?)))
        .collect()
}

fn simplify(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Ranks audio output devices by exact, prefix, then substring match.
fn match_audio_device<'a>(wanted: &str, devices: &'a [(u32, String)]) -> Option<&'a (u32, String)> {
    let wanted = simplify(wanted);
    if wanted.is_empty() {
        return None;
    }
    devices
        .iter()
        .filter_map(|entry| {
            let simple = simplify(&entry.1);
            let rank = if simple == wanted {
                0
            } else if simple.starts_with(&wanted) {
                1
            } else if simple.contains(&wanted) {
                2
            } else {
                return None;
            };
            Some((rank, entry.1.len(), entry))
        })
        .min_by_key(|(r, len, _)| (*r, *len))
        .map(|(_, _, entry)| entry)
}

fn display_services_brightness(set: Option<f32>) -> Result<f32, String> {
    type GetFn = unsafe extern "C" fn(u32, *mut f32) -> i32;
    type SetFn = unsafe extern "C" fn(u32, f32) -> i32;

    let (Ok(path), Ok(get_sym), Ok(set_sym)) = (
        CString::new("/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices"),
        CString::new("DisplayServicesGetBrightness"),
        CString::new("DisplayServicesSetBrightness"),
    ) else {
        return Err("invalid framework path".into());
    };

    // SAFETY: `dlopen`/`dlsym` only read valid C strings; null pointers are checked.
    unsafe {
        let lib = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
        if lib.is_null() {
            return Err("DisplayServices framework is not available.".into());
        }
        let get_ptr = libc::dlsym(lib, get_sym.as_ptr());
        let set_ptr = libc::dlsym(lib, set_sym.as_ptr());
        if get_ptr.is_null() || set_ptr.is_null() {
            return Err("Brightness control is not supported on this display.".into());
        }
        let get_fn: GetFn = std::mem::transmute(get_ptr);
        let set_fn: SetFn = std::mem::transmute(set_ptr);
        let display = CGMainDisplayID();

        if let Some(target) = set {
            let clamped = target.clamp(0.0, 1.0);
            if set_fn(display, clamped) != 0 {
                return Err(
                    "Could not set brightness (external displays often do not support software brightness)."
                        .into(),
                );
            }
        }
        let mut current = 0.0f32;
        if get_fn(display, &mut current) != 0 {
            return Err(
                "Could not read brightness (external displays often do not support software brightness)."
                    .into(),
            );
        }
        Ok(current.clamp(0.0, 1.0))
    }
}

fn clamp_brightness_percent(level: u64) -> f32 {
    (level.min(100) as f32) / 100.0
}

/// Extracts the BSD device name (e.g. `en0`) for the Wi-Fi hardware port from
/// `networksetup -listallhardwareports` output.
fn parse_wifi_device(output: &str) -> Option<String> {
    let mut is_wifi = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(port) = trimmed.strip_prefix("Hardware Port:") {
            let port = port.trim().to_lowercase();
            is_wifi = port == "wi-fi" || port == "airport";
        } else if is_wifi && let Some(dev) = trimmed.strip_prefix("Device:") {
            let dev = dev.trim();
            if !dev.is_empty() {
                return Some(dev.to_owned());
            }
        } else if trimmed.is_empty() {
            is_wifi = false;
        }
    }
    None
}

async fn run_cmd(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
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

/// Controls display brightness, audio output device, and Wi-Fi power.
pub struct DeviceControl;

impl Tool for DeviceControl {
    fn name(&self) -> &'static str {
        "device_control"
    }

    fn description(&self) -> &'static str {
        "Control display brightness, audio output device, or Wi-Fi."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "brightness_set",
                        "brightness_up",
                        "brightness_down",
                        "list_audio_outputs",
                        "set_audio_output",
                        "wifi_on",
                        "wifi_off"
                    ]
                },
                "level": {
                    "type": "integer",
                    "description": "0-100 (brightness_set)"
                },
                "device": {
                    "type": "string",
                    "maxLength": 100,
                    "description": "Output device name (set_audio_output)"
                }
            },
            "required": ["action"]
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Write,
            permissions: &[],
            timeout: Duration::from_secs(15),
            output_cap: 2048,
            always_needs_approval: false,
            reads_untrusted: true,
        }
    }

    fn finishes_silently(&self, arguments: &Value) -> bool {
        arguments["action"].as_str() != Some("list_audio_outputs")
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let action = arguments["action"].as_str().unwrap_or_default();
        let input = arguments["device"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| arguments["level"].as_u64().map(|l| format!("{l}%")))
            .unwrap_or_default();
        Preview {
            title: format!("Device: {}", action.replace('_', " ")),
            input,
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let action = arguments["action"].as_str().unwrap_or_default();
            match action {
                "brightness_set" => {
                    let Some(level) = arguments["level"].as_u64() else {
                        return ToolResult::error(
                            "invalid_arguments",
                            "level (0 to 100) is required for brightness_set",
                        );
                    };
                    let target = clamp_brightness_percent(level);
                    match display_services_brightness(Some(target)) {
                        Ok(now) => ToolResult::ok(format!(
                            "Brightness is {}%.",
                            (now * 100.0).round() as u32
                        )),
                        Err(e) => ToolResult::error("brightness_failed", e),
                    }
                }
                "brightness_up" | "brightness_down" => {
                    let delta = if action == "brightness_up" {
                        BRIGHTNESS_STEP
                    } else {
                        -BRIGHTNESS_STEP
                    };
                    match display_services_brightness(None)
                        .and_then(|cur| display_services_brightness(Some(cur + delta)))
                    {
                        Ok(now) => ToolResult::ok(format!(
                            "Brightness is {}%.",
                            (now * 100.0).round() as u32
                        )),
                        Err(e) => ToolResult::error("brightness_failed", e),
                    }
                }
                "list_audio_outputs" => {
                    let outputs = list_audio_outputs();
                    let current = default_output_device();
                    if outputs.is_empty() {
                        return ToolResult::error(
                            "no_audio_outputs",
                            "No audio output devices found.",
                        );
                    }
                    let lines: Vec<String> = outputs
                        .iter()
                        .map(|(id, name)| {
                            if Some(*id) == current {
                                format!("- {name} (active)")
                            } else {
                                format!("- {name}")
                            }
                        })
                        .collect();
                    ToolResult::ok(lines.join("\n"))
                }
                "set_audio_output" => {
                    let wanted = arguments["device"].as_str().unwrap_or_default().trim();
                    if wanted.is_empty() {
                        return ToolResult::error(
                            "invalid_arguments",
                            "device name is required for set_audio_output",
                        );
                    }
                    let outputs = list_audio_outputs();
                    let Some((id, name)) = match_audio_device(wanted, &outputs) else {
                        let available: Vec<&str> =
                            outputs.iter().map(|(_, n)| n.as_str()).collect();
                        return ToolResult::error(
                            "device_not_found",
                            format!(
                                "No audio output matched “{wanted}”. Available: {}",
                                available.join(", ")
                            ),
                        );
                    };
                    match set_default_output_device(*id) {
                        Ok(()) => ToolResult::ok(format!("Switched audio output to {name}.")),
                        Err(code) => ToolResult::error(
                            "audio_switch_failed",
                            format!("Could not switch to {name} (CoreAudio status {code})."),
                        ),
                    }
                }
                "wifi_on" | "wifi_off" => {
                    let state = if action == "wifi_on" { "on" } else { "off" };
                    let ports =
                        match run_cmd("/usr/sbin/networksetup", &["-listallhardwareports"]).await {
                            Ok(out) => out,
                            Err(e) => return ToolResult::error("wifi_failed", e),
                        };
                    let Some(dev) = parse_wifi_device(&ports) else {
                        return ToolResult::error(
                            "wifi_not_found",
                            "No Wi-Fi interface found on this Mac.",
                        );
                    };
                    match run_cmd("/usr/sbin/networksetup", &["-setairportpower", &dev, state])
                        .await
                    {
                        Ok(_) => ToolResult::ok(format!("Wi-Fi turned {state}.")),
                        Err(e) => ToolResult::error("wifi_failed", e),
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
    fn parses_wifi_device_from_networksetup_output() {
        let sample = "\
Hardware Port: Thunderbolt Ethernet
Device: en4
Ethernet Address: 00:11:22:33:44:55

Hardware Port: Wi-Fi
Device: en0
Ethernet Address: aa:bb:cc:dd:ee:ff

Hardware Port: Bluetooth PAN
Device: en3
";
        assert_eq!(parse_wifi_device(sample).as_deref(), Some("en0"));
        assert_eq!(
            parse_wifi_device("Hardware Port: Ethernet\nDevice: en1\n"),
            None
        );
    }

    #[test]
    fn matches_audio_output_by_exact_prefix_then_contains() {
        let devices = vec![
            (1, "MacBook Pro Speakers".into()),
            (2, "Yanis's AirPods Pro".into()),
            (3, "External Display Audio".into()),
        ];
        assert_eq!(
            match_audio_device("airpods", &devices).map(|d| d.0),
            Some(2)
        );
        assert_eq!(
            match_audio_device("speakers", &devices).map(|d| d.0),
            Some(1)
        );
        assert_eq!(match_audio_device("unknown", &devices), None);
    }

    #[test]
    fn brightness_percent_clamps_to_unit_interval() {
        assert_eq!(clamp_brightness_percent(0), 0.0);
        assert_eq!(clamp_brightness_percent(50), 0.5);
        assert_eq!(clamp_brightness_percent(150), 1.0);
    }

    #[test]
    fn schema_validates_actions() {
        let s = DeviceControl.parameters_schema();
        assert!(schema::validate(&s, &json!({"action": "brightness_set", "level": 40})).is_ok());
        assert!(
            schema::validate(
                &s,
                &json!({"action": "set_audio_output", "device": "AirPods"})
            )
            .is_ok()
        );
        assert!(schema::validate(&s, &json!({"action": "reboot"})).is_err());
        assert!(DeviceControl.finishes_silently(&json!({"action": "brightness_up"})));
        assert!(DeviceControl.finishes_silently(&json!({"action": "wifi_off"})));
        assert!(!DeviceControl.finishes_silently(&json!({"action": "list_audio_outputs"})));
    }
}
