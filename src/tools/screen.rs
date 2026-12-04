//! Captures the Mac's screen as a downscaled JPEG and attaches it to the
//! tool result for multimodal models.
//!
//! Temporary files are always removed via RAII (`TempFile`).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

use super::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

const MAX_DIMENSION: &str = "1280";
const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Standard RFC 4648 base64 encoder with no external crate dependency.
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Captures the main screen and returns it as a multimodal image attachment.
pub struct CaptureScreen;

impl Tool for CaptureScreen {
    fn name(&self) -> &'static str {
        "capture_screen"
    }

    fn description(&self) -> &'static str {
        "Take a screenshot of the user's main display so you can see what is on screen (errors, \
         charts, UI, images, text). Use only when the user asks about what is visually on screen."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "display": {
                    "type": "integer",
                    "description": "Display number (1 for main display, default 1)"
                }
            }
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Read,
            permissions: &[],
            timeout: Duration::from_secs(15),
            output_cap: 512,
            always_needs_approval: false,
            reads_untrusted: true,
        }
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let display = arguments["display"].as_u64().unwrap_or(1);
        Preview {
            title: "Capture screen".into(),
            input: format!("Display {display}"),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let display = arguments["display"].as_u64().unwrap_or(1).clamp(1, 8);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("winny-screen-{}-{seq}.jpg", std::process::id()));
            let temp = TempFile(path);
            let path_str = temp.0.to_string_lossy().into_owned();
            let display_str = display.to_string();

            let cap = Command::new("/usr/sbin/screencapture")
                .args(["-x", "-t", "jpg", "-D", &display_str, &path_str])
                .kill_on_drop(true)
                .output()
                .await;

            match cap {
                Ok(out) if out.status.success() => {}
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                    return ToolResult::error(
                        "screen_capture_failed",
                        if stderr.is_empty() {
                            "Could not capture screen. Tell the user to allow Screen Recording \
                             for winny in System Settings, Privacy & Security, Screen Recording."
                                .into()
                        } else {
                            stderr
                        },
                    );
                }
                Err(e) => return ToolResult::error("screen_capture_failed", e.to_string()),
            }

            // Downscale to keep payload size and latency low.
            let _ = Command::new("/usr/bin/sips")
                .args(["-Z", MAX_DIMENSION, "-s", "formatOptions", "75", &path_str])
                .kill_on_drop(true)
                .output()
                .await;

            let bytes = match fs::read(&temp.0) {
                Ok(b) if !b.is_empty() => b,
                Ok(_) => {
                    return ToolResult::error(
                        "screen_capture_empty",
                        "Screen capture produced an empty image. Check Screen Recording permission.",
                    );
                }
                Err(e) => return ToolResult::error("screen_capture_failed", e.to_string()),
            };

            if bytes.len() > MAX_IMAGE_BYTES {
                return ToolResult::error(
                    "screen_capture_too_large",
                    "Captured screenshot exceeded the 2 MB limit.",
                );
            }

            let kb = bytes.len().div_ceil(1024);
            let encoded = base64_encode(&bytes);
            ToolResult::ok_with_image(
                format!("Captured display {display} ({kb} KB JPEG)."),
                "image/jpeg",
                encoded,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema;

    #[test]
    fn base64_encodes_rfc4648_test_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn declaration_is_untrusted_read_and_schema_validates() {
        let d = CaptureScreen.declaration();
        assert_eq!(d.risk, Risk::Read);
        assert!(d.reads_untrusted);
        assert!(!d.always_needs_approval);
        let s = CaptureScreen.parameters_schema();
        assert!(schema::validate(&s, &json!({})).is_ok());
        assert!(schema::validate(&s, &json!({"display": 1})).is_ok());
        assert!(schema::validate(&s, &json!({"display": "main"})).is_err());
    }
}
