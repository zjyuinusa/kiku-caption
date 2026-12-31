//! Safe wrapper around the sherpa-onnx C API, loaded at run time with `libloading` from
//! `<app>/tools/sherpa-onnx/` (see `scripts/fetch-sherpa-onnx.sh`).
//!
//! * [`SherpaRuntime`] — the loaded library, version-pinned to [`SHERPA_ONNX_VERSION`]; share the `Arc`.
//! * [`CtcRecognizer`] — offline NeMo CTC recognition, greedy (`kiku-ctc` adds hotwords), `Send + Sync`.
//! * [`OfflineRecognizer`] — NeMo / Zipformer transducers with optional per-stream hotwords,
//!   and greedy Whisper and SenseVoice, `Send + Sync`.
//! * [`OnlineRecognizer`] — streaming transducers (Nemotron 3.5 ASR streaming); one
//!   [`OnlineStream`] per utterance, `Send`.
//! * [`SileroVad`] — streaming VAD (`kiku_speech::VoiceActivityDetector`), `Send`, one per stream.
//! * [`SpeakerEmbedder`] — speaker voiceprints (`kiku_speech::SpeakerEmbedder`), `Send + Sync`.
//! * [`OfflineTts`] — offline speech synthesis (Supertonic), `Send`.
//!
//! All calls are synchronous and CPU-bound: run them from `spawn_blocking` or a dedicated thread.
//! Every native handle is freed in `Drop`; each wrapper holds the runtime `Arc`, so the library
//! outlives the handles. Errors carry stable codes ([`SherpaError::code`]) and convert into
//! `kiku_speech::SpeechError`.

mod ctc;
mod error;
mod ffi;
mod hotwords;
mod local;
mod offline;
mod online;
mod runtime;
mod speaker;
mod tts;
mod vad;
mod whisper;

pub use ctc::{CtcModelConfig, CtcRecognizer};
pub use error::SherpaError;
pub use hotwords::{EncodedHotwords, HotwordEncoder};
pub use local::{
    ENGLISH_HOTWORD_SCORE, LocalDecoder, LocalModelSpec, LocalRecognizer, build_local_recognizer, offline_model, online_model,
    recognizer_language,
};
pub use offline::{DEFAULT_HOTWORD_SCORE, OfflineModel, OfflineModelConfig, OfflineRecognizer};
pub use online::{HotwordSpelling, LEAD_PADDING_SECONDS, OnlineModelConfig, OnlineRecognizer, OnlineStream, TAIL_PADDING_SECONDS};
pub use runtime::{LIBRARY_FILE_NAME, SherpaRuntime};
pub use speaker::{SpeakerEmbedder, SpeakerEmbedderConfig, cosine_similarity};
pub use tts::{OfflineTts, SUPERTONIC_FILES, SupertonicFiles, TtsAudio, TtsGenerateOptions};
pub use vad::{SileroVad, VAD_WINDOW_SIZE, VadConfig};
pub use whisper::{WHISPER_MAX_SECONDS, clean_whisper_text, split_for_whisper};

/// The exact sherpa-onnx release the FFI declarations were copied from. Any other library is
/// refused at load time (struct layouts change between releases).
pub const SHERPA_ONNX_VERSION: &str = "2.0.4";

/// Sample rate of all audio passed to sherpa-onnx (16 kHz mono).
pub const SAMPLE_RATE: u32 = kiku_speech::SAMPLE_RATE;

/// Fbank feature dimension sherpa-onnx models default to (NeMo CTC uses it; NeMo transducers 128).
pub(crate) const FEATURE_DIM: i32 = 80;

#[cfg(test)]
mod tests {
    fn assert_send<T: Send>() {}
    fn assert_sync<T: Sync>() {}

    /// Documents the thread bounds the wrappers promise: the runtime, recognizers and speaker
    /// embedder are shared across threads; a VAD or a stream is `Send` only (one thread at a time).
    #[test]
    fn thread_bounds() {
        assert_send::<crate::SherpaRuntime>();
        assert_sync::<crate::SherpaRuntime>();
        assert_send::<crate::CtcRecognizer>();
        assert_sync::<crate::CtcRecognizer>();
        assert_send::<crate::OfflineRecognizer>();
        assert_sync::<crate::OfflineRecognizer>();
        assert_send::<crate::SpeakerEmbedder>();
        assert_sync::<crate::SpeakerEmbedder>();
        assert_send::<crate::SileroVad>();
        assert_send::<crate::OnlineRecognizer>();
        assert_sync::<crate::OnlineRecognizer>();
        assert_send::<crate::OnlineStream>();
        assert_send::<crate::OfflineTts>();
    }
}
