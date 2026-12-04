//! Synthesized chimes, so the bundle ships no audio files.

use std::f32::consts::TAU;
use std::time::Duration;

const RATE: u32 = 44_100;
/// Peak amplitude as a fraction of full scale: soft on purpose.
const VOLUME: f32 = 0.18;
const FADE_IN: f32 = 0.005;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chime {
    /// The microphone is open.
    Wake,
    /// The request finished without anything to read.
    Done,
}

/// Notes as frequency in hertz and length in seconds.
fn notes(chime: Chime) -> &'static [(f32, f32)] {
    match chime {
        // A short rising fourth.
        Chime::Wake => &[(587.33, 0.07), (783.99, 0.09)],
        // A higher, longer falling third.
        Chime::Done => &[(1318.51, 0.09), (1046.50, 0.22)],
    }
}

pub fn duration(chime: Chime) -> Duration {
    Duration::from_secs_f32(notes(chime).iter().map(|(_, seconds)| seconds).sum())
}

/// The chime as a 16-bit mono WAV file.
pub fn wav(chime: Chime) -> Vec<u8> {
    let samples: Vec<i16> = notes(chime)
        .iter()
        .flat_map(|&(frequency, seconds)| tone(frequency, seconds))
        .collect();
    let data = u32::try_from(samples.len() * 2).unwrap_or(0);
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // bytes per frame
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// A sine with a short fade in and a decay to silence, which avoids clicks.
fn tone(frequency: f32, seconds: f32) -> impl Iterator<Item = i16> {
    let count = (seconds * RATE as f32) as u32;
    (0..count).map(move |i| {
        let t = i as f32 / RATE as f32;
        let attack = (t / FADE_IN).min(1.0);
        let release = 1.0 - i as f32 / (count - 1) as f32;
        let sample = (TAU * frequency * t).sin() * attack * release * release;
        (sample * VOLUME * f32::from(i16::MAX)) as i16
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chimes_are_distinct_valid_and_click_free() {
        for chime in [Chime::Wake, Chime::Done] {
            let file = wav(chime);
            assert_eq!(&file[..4], b"RIFF");
            let declared = u32::from_le_bytes(file[40..44].try_into().unwrap());
            assert_eq!(declared as usize, file.len() - 44);
            assert_eq!(&file[44..46], [0, 0]);
            assert_eq!(&file[file.len() - 2..], [0, 0]);
            assert!(duration(chime) < Duration::from_millis(400));
        }
        assert_ne!(wav(Chime::Wake), wav(Chime::Done));
    }
}
