//! Microphone level: from PCM samples to a small number of loudness steps.

/// Loudest step. Zero is silence.
pub const STEPS: u8 = 8;

/// The quietest and loudest levels of the scale, in dBFS (decibels relative to
/// full scale).
const FLOOR: f32 = -50.0;
const CEILING: f32 = -20.0;

/// Root mean square amplitude of a buffer. An empty buffer is silent.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (sum / samples.len() as f32).sqrt()
}

/// The step an RMS amplitude falls on, linear in decibels.
pub fn step(rms: f32) -> u8 {
    if rms <= 0.0 {
        return 0;
    }
    let position = (20.0 * rms.log10() - FLOOR) / (CEILING - FLOOR);
    (position * f32::from(STEPS))
        .ceil()
        .clamp(0.0, f32::from(STEPS)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_of_empty_and_square_waves() {
        assert_eq!(rms(&[]), 0.0);
        assert!((rms(&[0.5, -0.5, 0.5, -0.5]) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn louder_audio_reaches_higher_steps() {
        assert_eq!(step(0.0), 0);
        assert_eq!(step(0.001), 0); // -60 dBFS: room noise
        assert!(step(0.008) > 0); // -42 dBFS: quiet speech
        assert!(step(0.03) > step(0.008));
        assert_eq!(step(0.5), STEPS);
    }
}
