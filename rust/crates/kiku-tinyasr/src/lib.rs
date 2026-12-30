//! TinyASR integration. One catalog entry per language (`tinyasr-ja`, `tinyasr-en-ru-uk`,
//! `tinyasr-zh`) is loaded through [`TinyasrRecognizer`], which implements
//! [`kiku_speech::OfflineTranscriber`] by running TinyASR's whole-recording full-context pass
//! ([`tinyasr::Transcription`]) on each buffer the local pipeline hands it.
//!
//! * **Threads.** TinyASR runs on one or more threads of its own (`Models::set_threads`); the
//!   call site stays blocking (its CPU-bound work still goes on the pipeline's blocking thread).
//! * **Hotwords.** The dictionary's terms bias the full-context pass through
//!   [`tinyasr::Transcription::set_context_phrases`]. Results are used as decoded (no rewrites).
//! * **Language.** Picked once at load time; TinyASR models are either single-language or carry
//!   a handful of related languages inside one file, and the catalog pins the one we recognize in.
//!
//! The `Session`-based live integration (TinyASR's streaming Zipformer pass that emits partial
//! and committed words with timestamps and end-of-turn probabilities) is a planned follow-up: it
//! needs a self-referential wrapper around `Arc<Models>` that holds the `Session<'m>` so the
//! streaming model fits the pipeline's [`kiku_speech::RecognizerStream`] shape. For now TinyASR
//! runs on the same "offline" path as the standard offline model (NeMo CTC, Parakeet v3, X-ASR):
//! the segment pipeline re-decodes the open segment every 1 s for partials and one more time at
//! segment close for the final.

use kiku_core::LocalModelType;
use kiku_speech::{OfflineTranscriber, SpeechError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Default context-biasing score TinyASR uses when the user has hotwords. TinyASR's own default
/// is defined by the crate ([`tinyasr::DEFAULT_CONTEXT_SCORE`]), but we keep our own constant so
/// the setting stays stable across upgrades of the TinyASR crate and matches the hotword scores
/// shared by the other local models (which also sit near 1.5–3.0).
pub const DEFAULT_HOTWORD_SCORE: f32 = 1.5;

/// How the TinyASR adapter is built: the pinned paths to the `.tzf` model and the `silero_vad.onnx`
/// TinyASR expects, the recognition language, and how many threads to use.
#[derive(Debug, Clone)]
pub struct TinyasrSpec {
    pub model_type: LocalModelType,
    /// Looks up a file of the entry by catalog file name; the catalog already pins which files
    /// exist (`<lang>.tzf` and `silero_vad.onnx`), so this mirrors `kiku-sherpa`.
    pub paths: TinyasrPaths,
    pub num_threads: usize,
    /// Recognition language code (`ja`, `en`, `zh`). It must be one of the languages the pinned
    /// TinyASR file covers; in our catalog the one-language files are named after their only
    /// code, and the `en-ru-uk` file carries English (we only ever ask for the English subtree).
    pub language: String,
    /// `Some`: bias the full-context pass with these phrases. `None`: no biasing.
    pub hotwords: Option<Vec<String>>,
    /// Per-phrase context score; `None` keeps [`DEFAULT_HOTWORD_SCORE`].
    pub hotword_score: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct TinyasrPaths {
    pub tzf: PathBuf,
    pub vad: PathBuf,
}

/// A loaded TinyASR recognizer. Cloneable through `Arc` inside the caller; the models themselves
/// are read-only and shared across calls to [`OfflineTranscriber::transcribe`].
pub struct TinyasrRecognizer {
    // tinyasr's Models owns its parsed weights. Wrapping it in Arc here keeps the whole struct
    // Clone-friendly if we ever expose it that way, and matches how sherpa-onnx's OfflineRecognizer
    // is shared through Arc<dyn OfflineTranscriber>.
    models: Arc<tinyasr::Models>,
    language: String,
    hotwords: Mutex<Option<Vec<String>>>,
    hotword_score: f32,
}

impl TinyasrRecognizer {
    /// Loads the model files and configures threads. Blocking (reads large files).
    pub fn load(spec: &TinyasrSpec) -> Result<Self, SpeechError> {
        if !spec.model_type.is_tinyasr() {
            return Err(SpeechError::new("model_not_found", "not a TinyASR catalog entry"));
        }
        let mut models = tinyasr::Models::load_file(&spec.paths.tzf, &spec.paths.vad)
            .map_err(|e| SpeechError::new("model_not_found", format!("TinyASR 模型加载失败：{e}")))?;
        if spec.num_threads > 1 {
            models.set_threads(spec.num_threads);
        }
        let hotword_score = spec.hotword_score.unwrap_or(DEFAULT_HOTWORD_SCORE);
        Ok(Self {
            models: Arc::new(models),
            language: spec.language.clone(),
            hotwords: Mutex::new(spec.hotwords.clone()),
            hotword_score,
        })
    }

    fn apply_hotwords(&self, transcription: &mut tinyasr::Transcription) {
        if let Some(terms) = self.hotwords.lock().unwrap().as_ref() {
            let refs: Vec<&str> = terms.iter().map(String::as_str).collect();
            transcription.set_context_phrases(&refs, self.hotword_score);
        }
    }
}

impl OfflineTranscriber for TinyasrRecognizer {
    fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
        // TinyASR expects mono f32 in [-1, 1] at 16 kHz, which matches kiku-speech's own format.
        let mut t = tinyasr::Transcription::new(&self.models, &self.language, tinyasr::DEFAULT_BEAM)
            .map_err(|e| SpeechError::new("engine", format!("TinyASR 语言初始化失败：{e}")))?;
        self.apply_hotwords(&mut t);
        if !samples.is_empty() {
            t.push(samples);
        }
        t.finish();
        let mut text = String::new();
        for words in &mut t {
            for word in words {
                // `join = true` means "no space before this token" (characters, syllables). The
                // pipeline treats the returned string as raw characters: following the TinyASR
                // crate rule keeps spacing right for Khmer / Chinese / Japanese and European
                // languages alike.
                if !word.join && !text.is_empty() && !text.ends_with(char::is_whitespace) {
                    text.push(' ');
                }
                text.push_str(&word.text);
            }
        }
        Ok(text)
    }

    fn set_hotwords(&self, hotwords: &[String]) {
        let next = if hotwords.is_empty() { None } else { Some(hotwords.to_vec()) };
        *self.hotwords.lock().unwrap() = next;
    }
}

/// Resolves the catalog files a TinyASR entry needs from an install directory.
pub fn paths_from_dir(dir: &Path, language: &str) -> TinyasrPaths {
    let tzf_name = match language {
        "ja" => "ja.tzf",
        "zh" => "zh.tzf",
        "en" => "en-ru-uk.tzf",
        other => {
            tracing::warn!(lang = %other, "unknown TinyASR language, falling back to ja.tzf");
            "ja.tzf"
        }
    };
    TinyasrPaths { tzf: dir.join(tzf_name), vad: dir.join("silero_vad.onnx") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_to_file_name() {
        let dir = Path::new("M").join("tinyasr-en-ru-uk");
        assert_eq!(paths_from_dir(&dir, "en").tzf.file_name().unwrap(), "en-ru-uk.tzf");
        assert_eq!(paths_from_dir(&dir, "ja").tzf.file_name().unwrap(), "ja.tzf");
        assert_eq!(paths_from_dir(&dir, "zh").tzf.file_name().unwrap(), "zh.tzf");
        // The VAD name is always the same catalog file.
        assert_eq!(paths_from_dir(&dir, "en").vad.file_name().unwrap(), "silero_vad.onnx");
    }

    #[test]
    fn load_rejects_non_tinyasr_types() {
        let spec = TinyasrSpec {
            model_type: LocalModelType::NemoCtc,
            paths: TinyasrPaths { tzf: PathBuf::new(), vad: PathBuf::new() },
            num_threads: 2,
            language: "ja".into(),
            hotwords: None,
            hotword_score: None,
        };
        // `TinyasrRecognizer` isn't `Debug`, so unwrap_err() can't be used. Match the error directly.
        match TinyasrRecognizer::load(&spec) {
            Err(e) => assert_eq!(e.code, "model_not_found"),
            Ok(_) => panic!("expected an error for a non-TinyASR model type"),
        }
    }
}
