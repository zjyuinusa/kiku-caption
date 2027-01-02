//! Engine-neutral building blocks shared by the two caption modes.
//!
//! * Local mode: an [`OfflineTranscriber`] (a CTC model such as Parakeet-ja, run through
//!   sherpa-onnx in `kiku-sherpa`) recognizes whole 16 kHz buffers synchronously.
//! * API mode: a [`SegmentTranscriber`] (a multimodal LLM behind an OpenAI-compatible endpoint,
//!   implemented in `kiku-ai`) transcribes one VAD segment per request.
//! * Both modes may use a local [`VoiceActivityDetector`] and a local [`SpeakerEmbedder`]
//!   (implemented in `kiku-sherpa`). Speaker embeddings never leave the machine and are never stored.
//!
//! This crate only defines the traits; it does not depend on sherpa-onnx or on the HTTP client.

use crate::SpeechError;
use async_trait::async_trait;
use std::time::Duration;

/// Converts 16-bit PCM to the `[-1, 1]` float samples the ONNX models expect.
pub fn i16_to_f32(pcm: &[i16]) -> Vec<f32> {
    pcm.iter().map(|&s| s as f32 / 32768.0).collect()
}

/// Inverse of [`i16_to_f32`] (exact for samples produced by it; clamps anything else).
pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples.iter().map(|&x| (x * 32768.0).round().clamp(-32768.0, 32767.0) as i16).collect()
}

/// A loaded local model. Every model recognizes one complete 16 kHz mono buffer
/// ([`Self::transcribe`]: file transcription, and the segments of the local caption pipeline). A
/// streaming model ([`Self::is_streaming`], e.g. Nemotron for Japanese) also decodes an utterance
/// while it is being spoken ([`Self::open_stream`]); the local pipeline then captions from streams.
/// Implementations are CPU-bound and blocking: call them from `spawn_blocking`.
pub trait OfflineTranscriber: Send + Sync {
    fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError>;

    /// Shortest wait between later partials. Combined with the session interval by taking the
    /// longer of the two, so a cheap model can still refresh at the configured pace.
    fn min_partial_interval(&self) -> Duration {
        Duration::ZERO
    }

    /// True for a model whose live decode is cheap enough to refresh at the configured interval
    /// however long the sentence gets. Otherwise the wait grows with the sentence
    /// ([`crate::pace`]).
    fn steady_partials(&self) -> bool {
        false
    }

    /// Live partial of one whole open window: always a single decode of all `samples`, so its
    /// text is consistent on its own (never spliced onto an earlier partial). The default runs
    /// [`Self::transcribe`]; a model may use a cheaper decode for live text, the final still
    /// comes from [`Self::transcribe`].
    fn transcribe_partial(&self, samples: &[f32]) -> Result<String, SpeechError> {
        self.transcribe(samples)
    }

    /// Replaces the hotword list of a model that biases decoding (local mode with a non-empty
    /// dictionary). Called when a warm model is handed to a new session. Models without hotword
    /// support ignore it.
    fn set_hotwords(&self, _hotwords: &[String]) {}

    /// True for a costly model that decodes one buffer at a time (Whisper). The caption pipeline
    /// then starts no partial while a final waits and rests after each partial.
    fn paces_partials(&self) -> bool {
        false
    }

    /// True when [`Self::open_stream`] works.
    fn is_streaming(&self) -> bool {
        false
    }

    /// Starts one utterance on a streaming model.
    fn open_stream(&self) -> Result<Box<dyn RecognizerStream>, SpeechError> {
        Err(SpeechError::new("unsupported", "this model does not stream"))
    }
}

/// One utterance decoded incrementally by a streaming model. Blocking, CPU-bound; one thread at
/// a time.
pub trait RecognizerStream: Send {
    /// Feeds 16 kHz mono samples, decodes every chunk that is ready and returns the text so far.
    fn accept(&mut self, samples: &[f32]) -> Result<String, SpeechError>;
    /// Ends the utterance (trailing padding, end of input), decodes the rest and returns the
    /// final text.
    fn finish(&mut self) -> Result<String, SpeechError>;
    /// The tokens of the text so far with the time each was emitted, in seconds from the first
    /// sample fed. Empty when the model does not report them.
    fn token_times(&self) -> Vec<(String, f32)> {
        Vec::new()
    }
}

/// Context for one API transcription request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranscribeContext {
    /// "ja", "zh", "en", ...
    pub language: String,
    /// Domain hint from the active dictionary profile.
    pub prompt: Option<String>,
    /// Terms that should be spelled exactly as given (the dictionary's hotwords, without score
    /// suffixes). The result is used as it comes: nothing rewrites it.
    pub hotwords: Vec<String>,
}

/// Transcribes one complete speech segment (16 kHz mono i16) remotely.
#[async_trait]
pub trait SegmentTranscriber: Send + Sync {
    async fn transcribe(&self, pcm: &[i16], context: &TranscribeContext) -> Result<String, SpeechError>;
}

/// One detected speech segment. `start` is relative to the first sample fed to the detector.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeechSegment {
    pub start: Duration,
    pub samples: Vec<f32>,
}

impl SpeechSegment {
    pub fn end(&self) -> Duration {
        self.start + Duration::from_secs_f64(self.samples.len() as f64 / crate::SAMPLE_RATE as f64)
    }
}

/// A streaming voice activity detector (16 kHz mono). Feed audio in any chunk size; completed
/// segments become available from [`VoiceActivityDetector::pop`].
pub trait VoiceActivityDetector: Send {
    fn accept(&mut self, samples: &[f32]);
    /// Closes any open segment (end of stream).
    fn flush(&mut self);
    fn pop(&mut self) -> Option<SpeechSegment>;
    /// True while the detector is inside speech.
    fn is_speech(&self) -> bool;
}

/// Creates a fresh detector (one per meeting / file).
pub type VadFactory = std::sync::Arc<dyn Fn() -> Result<Box<dyn VoiceActivityDetector>, SpeechError> + Send + Sync>;

/// Computes a speaker embedding (voiceprint) for one segment. Blocking, CPU-bound.
pub trait SpeakerEmbedder: Send + Sync {
    fn embed(&self, samples: &[f32]) -> Result<Vec<f32>, SpeechError>;
}
