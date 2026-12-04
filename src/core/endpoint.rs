//! Endpointing: deciding when the user has finished speaking.
//!
//! The clock is injected through every call, so tests need no real time.

use std::time::{Duration, Instant};

/// Silence after speech that sends the request.
pub const SILENCE: Duration = Duration::from_millis(750);
/// How long to wait for the first words.
pub const NO_SPEECH: Duration = Duration::from_secs(6);
/// Longest recording. Speech that is still going is sent as it stands.
pub const MAX_RECORDING: Duration = Duration::from_secs(60);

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
    transcript: String,
    decided: bool,
}

impl Endpointer {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            last_change: None,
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

    /// Returns a verdict at most once.
    pub fn tick(&mut self, now: Instant) -> Option<Verdict> {
        if self.decided {
            return None;
        }
        let too_long = now.duration_since(self.started) >= MAX_RECORDING;
        let verdict = match self.last_change {
            Some(at) if too_long || now.duration_since(at) >= SILENCE => Verdict::Commit,
            None if now.duration_since(self.started) >= NO_SPEECH => Verdict::NoSpeech,
            _ => return None,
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
        assert_eq!(e.tick(t0 + 1249 * MS), None);
        assert_eq!(e.tick(t0 + 1250 * MS), Some(Verdict::Commit));
        assert_eq!(e.tick(t0 + 2000 * MS), None);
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
            assert_eq!(e.tick(t), None);
            t += 500 * MS;
        }
        e.heard(t0 + MAX_RECORDING, "the last word");
        assert_eq!(e.tick(t0 + MAX_RECORDING), Some(Verdict::Commit));
    }
}
