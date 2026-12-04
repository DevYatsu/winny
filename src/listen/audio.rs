//! Keeps other audio clean while winny listens: it records from the Mac's own
//! microphone rather than a Bluetooth headset's, and pauses music players
//! until the conversation ends.

use std::ffi::c_void;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

use crate::log::log;

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioUnitSetProperty(
        unit: *mut c_void,
        property: u32,
        scope: u32,
        element: u32,
        data: *const c_void,
        size: u32,
    ) -> i32;
    fn AudioUnitUninitialize(unit: *mut c_void) -> i32;
}

const fn code(name: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*name)
}

const SYSTEM: u32 = 1;
const GLOBAL: u32 = code(b"glob");
const INPUT: u32 = code(b"inpt");
/// `kAudioOutputUnitProperty_CurrentDevice`.
const CURRENT_DEVICE: u32 = 2000;
/// `kAudioHardwareIllegalOperationError` (`'nope'`).
const ILLEGAL_OPERATION: i32 = code(b"nope") as i32;

fn format_status(status: i32) -> String {
    let bytes = status.to_be_bytes();
    if bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        let tag = std::str::from_utf8(&bytes).unwrap_or("????");
        format!("'{tag}' ({status})")
    } else {
        status.to_string()
    }
}

fn read<T: Default>(object: u32, selector: &[u8; 4], scope: u32) -> Option<T> {
    let address = Address {
        selector: code(selector),
        scope,
        element: 0,
    };
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `value` has room for `size` bytes, the size this property has.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&raw mut value).cast(),
        )
    };
    (status == 0).then_some(value)
}

fn size_of_property(object: u32, selector: &[u8; 4], scope: u32) -> u32 {
    let address = Address {
        selector: code(selector),
        scope,
        element: 0,
    };
    let mut size = 0;
    // SAFETY: only the size is written.
    unsafe { AudioObjectGetPropertyDataSize(object, &address, 0, std::ptr::null(), &mut size) };
    size
}

fn devices() -> Vec<u32> {
    let size = size_of_property(SYSTEM, b"dev#", GLOBAL);
    let mut ids = vec![0u32; size as usize / 4];
    let address = Address {
        selector: code(b"dev#"),
        scope: GLOBAL,
        element: 0,
    };
    let mut size = size;
    // SAFETY: `ids` holds `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM,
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

fn is_bluetooth(device: u32) -> bool {
    matches!(read::<u32>(device, b"tran", GLOBAL), Some(t) if t == code(b"blue") || t == code(b"blea"))
}

/// The Mac's own microphone, when the default input is a Bluetooth headset.
/// Recording from a headset switches it to its call profile, which makes the
/// music it plays drop in quality and stutter.
fn built_in_instead() -> Option<u32> {
    let current = read::<u32>(SYSTEM, b"dIn ", GLOBAL)?;
    if !is_bluetooth(current) {
        return None;
    }
    devices().into_iter().find(|&device| {
        read::<u32>(device, b"tran", GLOBAL) == Some(code(b"bltn"))
            && size_of_property(device, b"stm#", INPUT) > 0
    })
}

/// Points an input audio unit at the built-in microphone when the default one
/// is a Bluetooth headset. Call before reading the unit's format.
///
/// Returns an error if the switch fails so the caller does not open the
/// Bluetooth headset microphone and trigger an A2DP-to-HFP reconfiguration.
///
/// # Safety
///
/// `unit` must be a live input AudioUnit, such as an `AVAudioInputNode`'s.
pub unsafe fn avoid_headset_microphone(unit: *mut c_void) -> Result<(), String> {
    let Some(device) = built_in_instead() else {
        return Ok(());
    };
    let set_device = || unsafe {
        AudioUnitSetProperty(
            unit,
            CURRENT_DEVICE,
            0,
            0,
            (&raw const device).cast(),
            size_of::<u32>() as u32,
        )
    };
    // SAFETY: the caller passes a live unit; the property takes a device id.
    let mut status = set_device();
    if status == ILLEGAL_OPERATION {
        // An already-initialized AUHAL rejects device changes with `'nope'`.
        // Uninitialize and retry once before giving up.
        unsafe { AudioUnitUninitialize(unit) };
        status = set_device();
    }
    if status == 0 {
        log!("recording from the built-in microphone, not the headset");
        Ok(())
    } else {
        let code = format_status(status);
        log!("could not switch to the built-in microphone: {code}");
        Err(format!(
            "Could not switch to the built-in microphone ({code}). Try again in a moment."
        ))
    }
}

/// Players winny can pause and resume exactly, by AppleScript.
const PLAYERS: [&str; 2] = ["Spotify", "Music"];

enum Command {
    Pause,
    Resume,
    Forget,
}

/// Commands run in order on one thread, so a resume never overtakes the
/// pause it undoes.
fn worker() -> &'static Mutex<Sender<Command>> {
    static WORKER: OnceLock<Mutex<Sender<Command>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut paused: Vec<&str> = Vec::new();
            for command in receiver {
                match command {
                    Command::Pause => {
                        for player in PLAYERS {
                            if !paused.contains(&player) && pause(player) {
                                paused.push(player);
                            }
                        }
                    }
                    // Only what winny paused plays again.
                    Command::Resume => paused.drain(..).for_each(resume),
                    Command::Forget => paused.clear(),
                }
            }
        });
        Mutex::new(sender)
    })
}

fn send(command: Command) {
    if let Ok(sender) = worker().lock() {
        let _ = sender.send(command);
    }
}

/// Pauses the music players that are playing.
pub fn pause_players() {
    send(Command::Pause);
}

/// Plays again what `pause_players` paused.
pub fn resume_players() {
    send(Command::Resume);
}

/// Leaves the players as the user set them: a "stop the music" during the
/// conversation must not be undone when it ends.
pub fn forget_players() {
    send(Command::Forget);
}

fn osascript(script: &str) -> Option<String> {
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Pauses `player` if it is playing. `is running` first, so a player that is
/// not open is never launched.
fn pause(player: &str) -> bool {
    let script = format!(
        "if application \"{player}\" is running then\n\
         tell application \"{player}\"\n\
         if player state is playing then\n\
         pause\n\
         return \"paused\"\n\
         end if\n\
         end tell\n\
         end if\n\
         return \"\""
    );
    osascript(&script).as_deref() == Some("paused")
}

fn resume(player: &str) {
    let script = format!(
        "if application \"{player}\" is running then tell application \"{player}\" to play"
    );
    if osascript(&script).is_none() {
        log!("could not resume {player}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_devices_are_listed() {
        let devices = devices();
        assert!(!devices.is_empty());
        // Informational: which microphone a headset would be swapped for.
        eprintln!("built-in instead of headset: {:?}", built_in_instead());
    }
}
