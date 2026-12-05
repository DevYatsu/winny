//! Endpointing: deciding when the user has finished speaking.
//!
//! The clock is injected through every call, so tests need no real time.

use std::time::{Duration, Instant};

/// Silence after speech that sends the request.
pub const SILENCE: Duration = Duration::from_millis(1500);
/// How long to wait for the first words.
pub const NO_SPEECH: Duration = Duration::from_secs(6);
/// Longest recording. Speech that is still going is sent as it stands.
pub const MAX_RECORDING: Duration = Duration::from_secs(60);
/// Minimum loudness step (`level::step`) that counts as active voice.
/// Steps 0–1 (<= -46.25 dBFS) are treated as room noise.
pub const VOICE_STEP: u8 = 2;
/// Maximum time voice activity alone can extend the deadline without a new
/// transcript update, so constant background noise cannot hang a recording.
pub const MAX_AUDIO_HOLD: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Speech ended: send the transcript.
    Commit,
    /// Nothing was said.
    NoSpeech,
}

pub struct Endpointer {
    started: Instant,
    last_change: Option<Instant>,
    last_voice: Option<Instant>,
    transcript: String,
    decided: bool,
}

impl Endpointer {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            last_change: None,
            last_voice: None,
            transcript: String::new(),
            decided: false,
        }
    }

    /// Records a partial transcript. Only a change of text counts as speech.
    pub fn heard(&mut self, now: Instant, transcript: &str) {
        let transcript = transcript.trim();
        if !transcript.is_empty() && transcript != self.transcript {
            self.transcript = transcript.to_owned();
            self.last_change = Some(now);
        }
    }

    /// Records the latest microphone loudness step. Voice above `VOICE_STEP`
    /// keeps the recording open while the recognizer catches up.
    pub fn heard_audio(&mut self, now: Instant, step: u8) {
        if step >= VOICE_STEP {
            self.last_voice = Some(now);
        }
    }

    /// Returns a verdict at most once.
    pub fn tick(&mut self, now: Instant) -> Option<Verdict> {
        if self.decided {
            return None;
        }
        let too_long = now.duration_since(self.started) >= MAX_RECORDING;
        let verdict = match self.last_change {
            Some(changed_at) => {
                let deadline = match self.last_voice {
                    Some(voice_at) if voice_at > changed_at => {
                        (voice_at + SILENCE).min(changed_at + MAX_AUDIO_HOLD)
                    }
                    _ => changed_at + SILENCE,
                };
                if too_long || now >= deadline {
                    Verdict::Commit
                } else {
                    return None;
                }
            }
            None => {
                let base = self.started + NO_SPEECH;
                let deadline = match self.last_voice {
                    Some(voice_at) => base.max((voice_at + SILENCE).min(base + MAX_AUDIO_HOLD)),
                    None => base,
                };
                if too_long || now >= deadline {
                    Verdict::NoSpeech
                } else {
                    return None;
                }
            }
        };
        self.decided = true;
        Some(verdict)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn commits_after_silence_following_speech() {
        let t0 = Instant::now();
        let mut e = Endpointer::new(t0);
        e.heard(t0 + 100 * MS, "open");
        e.heard(t0 + 500 * MS, "open github");
        assert_eq!(e.tick(t0 + 500 * MS + SILENCE - MS), None);
        assert_eq!(e.tick(t0 + 500 * MS + SILENCE), Some(Verdict::Commit));
        assert_eq!(e.tick(t0 + 500 * MS + SILENCE + 500 * MS), None);
    }

    #[test]
    fn an_unchanged_or_empty_transcript_does_not_extend_speech() {
        let t0 = Instant::now();
        let mut e = Endpointer::new(t0);
        e.heard(t0, "hi");
        e.heard(t0 + 700 * MS, "hi ");
        e.heard(t0 + 700 * MS, "");
        assert_eq!(e.tick(t0 + SILENCE), Some(Verdict::Commit));
    }

    #[test]
    fn active_voice_extends_recording_while_recognizer_lags() {
        let t0 = Instant::now();
        let mut e = Endpointer::new(t0);
        e.heard(t0 + 100 * MS, "open");
        // User pauses briefly, then resumes speaking before SILENCE elapses.
        let resume = t0 + 100 * MS + SILENCE - 200 * MS;
        e.heard_audio(resume, VOICE_STEP);
        // Past the original transcript deadline, recording stays open.
        assert_eq!(e.tick(t0 + 100 * MS + SILENCE), None);
        // Once the recognizer emits the new words, the hold window resets.
        let next_word = t0 + 100 * MS + SILENCE + 300 * MS;
        e.heard(next_word, "open github");
        assert_eq!(e.tick(next_word + SILENCE - MS), None);
        assert_eq!(e.tick(next_word + SILENCE), Some(Verdict::Commit));
    }

    #[test]
    fn room_noise_below_voice_threshold_does_not_extend_speech() {
        let t0 = Instant::now();
        let mut e = Endpointer::new(t0);
        e.heard(t0, "hi");
        e.heard_audio(t0 + SILENCE - 100 * MS, VOICE_STEP - 1);
        assert_eq!(e.tick(t0 + SILENCE), Some(Verdict::Commit));
    }

    #[test]
    fn constant_background_noise_still_commits_at_audio_hold_cap() {
        let t0 = Instant::now();
        let mut e = Endpointer::new(t0);
        e.heard(t0, "hi");
        let mut t = t0;
        while t < t0 + MAX_AUDIO_HOLD - 100 * MS {
            t += 100 * MS;
            e.heard_audio(t, VOICE_STEP);
            assert_eq!(e.tick(t), None);
        }
        e.heard_audio(t0 + MAX_AUDIO_HOLD, VOICE_STEP);
        assert_eq!(e.tick(t0 + MAX_AUDIO_HOLD), Some(Verdict::Commit));
    }

    #[test]
    fn active_voice_delays_no_speech_timeout_until_cap() {
        let t0 = Instant::now();
        let mut e = Endpointer::new(t0);
        e.heard_audio(t0 + NO_SPEECH - 200 * MS, VOICE_STEP);
        assert_eq!(e.tick(t0 + NO_SPEECH), None);
        // If voice stops and no words arrive, it times out after SILENCE.
        assert_eq!(
            e.tick(t0 + NO_SPEECH - 200 * MS + SILENCE),
            Some(Verdict::NoSpeech)
        );
    }

    #[test]
    fn times_out_without_speech() {
        let t0 = Instant::now();
        let mut e = Endpointer::new(t0);
        e.heard(t0 + 100 * MS, "  ");
        assert_eq!(e.tick(t0 + NO_SPEECH - MS), None);
        assert_eq!(e.tick(t0 + NO_SPEECH), Some(Verdict::NoSpeech));
    }

    #[test]
    fn unbroken_speech_is_sent_at_the_maximum_length() {
        let t0 = Instant::now();
        let mut e = Endpointer::new(t0);
        let mut t = t0;
        let mut words = String::new();
        while t < t0 + MAX_RECORDING - 500 * MS {
            words.push_str(" word");
            e.heard(t, &words);
            e.heard_audio(t, VOICE_STEP);
            assert_eq!(e.tick(t), None);
            t += 500 * MS;
        }
        e.heard(t0 + MAX_RECORDING, "the last word");
        e.heard_audio(t0 + MAX_RECORDING, VOICE_STEP);
        assert_eq!(e.tick(t0 + MAX_RECORDING), Some(Verdict::Commit));
    }
}
