//! Microphone level: from PCM samples to the number of lit speaker arcs.

pub const ARCS: u8 = 3;

/// Loudness thresholds in dBFS (decibels relative to full scale), one per arc.
const THRESHOLDS: [f32; ARCS as usize] = [-48.0, -36.0, -24.0];

/// Root mean square amplitude of a buffer. An empty buffer is silent.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (sum / samples.len() as f32).sqrt()
}

/// How many arcs an RMS amplitude lights. Zero means silence.
pub fn arcs(rms: f32) -> u8 {
    if rms <= 0.0 {
        return 0;
    }
    let db = 20.0 * rms.log10();
    THRESHOLDS.iter().filter(|t| db > **t).count() as u8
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
    fn louder_audio_lights_more_arcs() {
        assert_eq!(arcs(0.0), 0);
        assert_eq!(arcs(0.001), 0); // -60 dBFS: room noise
        assert_eq!(arcs(0.008), 1); // -42 dBFS
        assert_eq!(arcs(0.03), 2); // -30 dBFS
        assert_eq!(arcs(0.5), 3);
    }
}
