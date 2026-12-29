//! Live pauses for streaming recognition.
//!
//! The segment detector closes a segment only after its minimum silence (500 ms), so a speaker
//! who seldom pauses that long keeps one stream open for 15 s or more, and its caption (and the
//! translation, made from finals) waits for the end. [`PauseTracker`] runs a second detector next
//! to it, tuned to react quickly: Silero with a short minimum silence and a higher threshold, so
//! it reports "no speech" when the speech probability dips for about 100 ms between phrases. Once
//! the open stream's uncommitted audio is longer than [`PauseOptions::after`], a pause of
//! [`PauseOptions::pause`] (after [`PauseOptions::late_after`], [`PauseOptions::late_pause`]) is
//! reported to the stream worker, which commits the stream's text up to the pause as a final
//! (`local_stream`) while the stream keeps running.
//!
//! The stream is not restarted at the pause: on the Japanese test talk, restarting cost 1–1.5
//! points of CER (the new stream has no left context, and a "pause" inside a word, such as the
//! closure of a small っ, split the word between two streams). Committing by the tokens' times
//! keeps the recognition identical to an uncut stream; at worst a word is split between two
//! captions.
//!
//! Off (the "split long speech" setting), no pause is reported.

use crate::engines::{VadFactory, VoiceActivityDetector};
use crate::split::samples;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PauseOptions {
    /// Uncommitted audio longer than this is committed at a pause of [`Self::pause`].
    pub after: Duration,
    pub pause: Duration,
    /// Uncommitted audio longer than this is committed at a pause of [`Self::late_pause`].
    pub late_after: Duration,
    pub late_pause: Duration,
    /// The non-speech the pause detector needs before it reports it (its minimum silence); the
    /// pause is that much longer than the time it has reported no speech.
    pub detector_silence: Duration,
}

impl Default for PauseOptions {
    fn default() -> Self {
        Self {
            after: Duration::from_secs(5),
            pause: Duration::from_millis(300),
            late_after: Duration::from_secs(10),
            late_pause: Duration::from_millis(200),
            detector_silence: Duration::from_millis(PAUSE_VAD.min_silence_ms as u64),
        }
    }
}

impl PauseOptions {
    /// The pause that commits `len` samples of uncommitted audio, if that is long enough.
    fn needed(&self, len: u64) -> Option<u64> {
        if len >= samples(self.late_after) {
            Some(samples(self.late_pause))
        } else if len >= samples(self.after) {
            Some(samples(self.pause))
        } else {
            None
        }
    }
}

/// Settings of the pause detector (a second Silero next to the segment detector).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PauseVadSettings {
    /// Frames with a speech probability under this count as a pause. Higher than the segment
    /// detector's 0.5: in continuous speech (a talk while walking, music under the voice) the
    /// probability seldom falls under 0.5 between phrases, but it dips under this.
    pub threshold: f32,
    /// Equal to [`PauseOptions::detector_silence`].
    pub min_silence_ms: u32,
    /// A noise blip shorter than this does not end a pause.
    pub min_speech_ms: u32,
    pub max_speech_seconds: f32,
}

pub const PAUSE_VAD: PauseVadSettings = PauseVadSettings { threshold: 0.85, min_silence_ms: 100, min_speech_ms: 100, max_speech_seconds: 30.0 };

/// Pause commits for a streaming pipeline: the pause detector, the lengths, and the switch (read
/// on every chunk).
#[derive(Clone)]
pub struct PauseCommits {
    pub detector: VadFactory,
    pub options: PauseOptions,
    pub enabled: Arc<AtomicBool>,
}

/// A pause reported by [`PauseTracker::accept`], in absolute samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pause {
    /// Where the non-speech began.
    pub start: u64,
    /// Where it had lasted long enough (the end of the window that showed it).
    pub at: u64,
}

/// The pause detector fed in Silero windows (32 ms), so a pause is found to the window.
const WINDOW: usize = 512;

pub(crate) struct PauseTracker {
    detector: Box<dyn VoiceActivityDetector>,
    options: PauseOptions,
    enabled: Arc<AtomicBool>,
    fed: u64,
    /// Samples since the detector last reported speech.
    quiet: u64,
    /// This pause was already reported.
    reported: bool,
}

impl PauseTracker {
    pub(crate) fn new(detector: Box<dyn VoiceActivityDetector>, options: PauseOptions, enabled: Arc<AtomicBool>) -> Self {
        Self { detector, options, enabled, fed: 0, quiet: 0, reported: false }
    }

    /// Feeds the next chunk. `since`: where the open stream's uncommitted audio starts (`None`:
    /// no stream is open). Returns the first pause in the chunk that commits it.
    pub(crate) fn accept(&mut self, chunk: &[f32], since: Option<u64>) -> Option<Pause> {
        let on = self.enabled.load(Ordering::Relaxed);
        let mut found = None;
        for w in chunk.chunks(WINDOW) {
            self.detector.accept(w);
            while self.detector.pop().is_some() {}
            self.fed += w.len() as u64;
            if self.detector.is_speech() {
                self.quiet = 0;
                self.reported = false;
                continue;
            }
            self.quiet += w.len() as u64;
            if self.reported || found.is_some() || !on {
                continue;
            }
            let pos = self.fed;
            let Some(since) = since.filter(|&s| pos > s) else { continue };
            let Some(needed) = self.options.needed(pos - since) else { continue };
            let pause = self.quiet + samples(self.options.detector_silence);
            if pause >= needed {
                self.reported = true;
                found = Some(Pause { start: pos.saturating_sub(pause).max(since), at: pos });
            }
        }
        found
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::engines::SpeechSegment;
    use crate::split::time;
    use crate::SAMPLE_RATE;
    use std::collections::VecDeque;

    /// Speech while the amplitude is above 0.05. `is_speech` turns false `silence_ms` after the
    /// last loud sample; the segment runs from the first loud sample to the last one.
    pub(crate) struct EnergyVad {
        fed: u64,
        start: Option<u64>,
        quiet: u64,
        buf: Vec<f32>,
        out: VecDeque<SpeechSegment>,
        silence: u64,
    }

    impl EnergyVad {
        pub(crate) fn new(silence_ms: u64) -> Self {
            Self { fed: 0, start: None, quiet: 0, buf: Vec::new(), out: VecDeque::new(), silence: silence_ms * 16 }
        }
        fn close(&mut self) {
            if let Some(start) = self.start.take() {
                let keep = self.buf.len() - self.quiet as usize;
                self.out.push_back(SpeechSegment { start: time(start), samples: self.buf[..keep].to_vec() });
            }
            self.buf.clear();
            self.quiet = 0;
        }
    }

    impl VoiceActivityDetector for EnergyVad {
        fn accept(&mut self, samples: &[f32]) {
            for &s in samples {
                let loud = s.abs() > 0.05;
                if self.start.is_none() && loud {
                    self.start = Some(self.fed);
                }
                if self.start.is_some() {
                    self.buf.push(s);
                    self.quiet = if loud { 0 } else { self.quiet + 1 };
                    if self.quiet >= self.silence {
                        self.close();
                    }
                }
                self.fed += 1;
            }
        }
        fn flush(&mut self) {
            self.close();
        }
        fn pop(&mut self) -> Option<SpeechSegment> {
            self.out.pop_front()
        }
        fn is_speech(&self) -> bool {
            self.start.is_some()
        }
    }

    fn speech(parts: &[(f32, bool)]) -> Vec<f32> {
        parts
            .iter()
            .flat_map(|&(s, loud)| {
                (0..(s * SAMPLE_RATE as f32) as usize).map(move |i| if !loud { 0.0 } else if i % 2 == 0 { 0.5 } else { -0.5 })
            })
            .collect()
    }

    /// The pauses reported for `audio`, with the uncommitted audio starting at 0 and moving to
    /// each reported pause.
    fn pauses_switched(audio: &[f32], on: bool) -> Vec<(f32, f32)> {
        let mut t = PauseTracker::new(Box::new(EnergyVad::new(100)), PauseOptions::default(), Arc::new(AtomicBool::new(on)));
        let mut since = 0;
        let mut out = Vec::new();
        for chunk in audio.chunks(1_600) {
            if let Some(p) = t.accept(chunk, Some(since)) {
                out.push((p.start as f32 / 16_000.0, p.at as f32 / 16_000.0));
                since = p.at;
            }
        }
        out
    }

    fn pauses(audio: &[f32]) -> Vec<(f32, f32)> {
        pauses_switched(audio, true)
    }

    #[test]
    fn a_pause_before_the_minimum_length_is_not_reported() {
        assert_eq!(pauses(&speech(&[(3.0, true), (0.3, false), (3.0, true)])), []);
    }

    #[test]
    fn a_pause_after_the_minimum_length_is_reported_once_it_lasts() {
        let p = pauses(&speech(&[(6.0, true), (0.4, false), (4.0, true)]));
        assert_eq!(p.len(), 1, "{p:?}");
        // Reported once the pause has lasted 300 ms (to the 32 ms window); it began at 6.0 s.
        assert!((6.29..6.34).contains(&p[0].1), "{p:?}");
        assert!((5.98..6.04).contains(&p[0].0), "{p:?}");
    }

    #[test]
    fn a_short_pause_is_enough_once_the_uncommitted_audio_is_long() {
        // 11.2 s with a 200 ms pause at 4 s (too early), then a 250 ms pause.
        let p = pauses(&speech(&[(4.0, true), (0.2, false), (7.0, true), (0.25, false), (3.0, true)]));
        assert_eq!(p.len(), 1, "{p:?}");
        assert!((11.38..11.45).contains(&p[0].1), "{p:?}");
    }

    #[test]
    fn switched_off_reports_nothing() {
        assert_eq!(pauses_switched(&speech(&[(6.0, true), (0.4, false), (4.0, true)]), false), []);
    }
}
