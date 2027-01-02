//! TinyASR integration. One catalog entry per pack (`tinyasr-ja`, `tinyasr-fr-de`, ...) is
//! loaded through [`TinyasrRecognizer`], which implements
//! [`kiku_speech::OfflineTranscriber`] by running TinyASR's whole-recording full-context pass
//! ([`tinyasr::Transcription`]) on each buffer the local pipeline hands it.
//!
//! * **Threads.** TinyASR runs on one or more threads of its own (`Models::set_threads`); the
//!   call site stays blocking (its CPU-bound work still goes on the pipeline's blocking thread).
//! * **Hotwords.** The dictionary's terms bias the full-context pass through
//!   [`tinyasr::Transcription::set_context_phrases`]. Results are used as decoded (no rewrites).
//! * **Language.** Picked once at load time; TinyASR models are either single-language or carry
//!   a handful of related languages inside one file, and each decode names the one to recognize.
//! * **Live partials.** A partial is one greedy full-context pass over the whole open sentence
//!   ([`tinyasr::Transcription::preview`]), without the end-of-turn checks of the final decode,
//!   which cost at least one more encoder pass each. The closed segment is decoded once more with
//!   the default beam for the final.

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
    /// Recognition language code (`ja`, `fr`, ...). It must be one of the languages the pinned
    /// TinyASR file covers (`fr` or `de` for `fr-de.tzf`); loading fails otherwise.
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
        // Every decode names its language; check now that the pack has it.
        tinyasr::Transcription::new(&models, &spec.language, tinyasr::DEFAULT_BEAM)
            .map_err(|e| SpeechError::new("unsupported_language", format!("TinyASR 语言初始化失败：{e}")))?;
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

    fn start(&self, samples: &[f32], beam: usize) -> Result<tinyasr::Transcription<'_>, SpeechError> {
        // TinyASR expects mono f32 in [-1, 1] at 16 kHz, which matches kiku-speech's own format.
        let mut t = tinyasr::Transcription::new(&self.models, &self.language, beam)
            .map_err(|e| SpeechError::new("engine", format!("TinyASR 语言初始化失败：{e}")))?;
        if beam > 1 {
            // Only the beam search reads them; building them for every greedy partial is wasted work.
            self.apply_hotwords(&mut t);
        }
        t.push(samples);
        Ok(t)
    }

    fn decode(&self, samples: &[f32], beam: usize) -> Result<String, SpeechError> {
        let mut t = self.start(samples, beam)?;
        t.finish();
        let mut words = Vec::new();
        for piece in &mut t {
            words.extend(piece);
        }
        Ok(join_words(words))
    }
}

/// Joins TinyASR words the way the crate itself writes them: `join` means no space before the token.
fn join_words(words: impl IntoIterator<Item = tinyasr::Word>) -> String {
    let mut text = String::new();
    for word in words {
        if !word.join && !text.is_empty() && !text.ends_with(char::is_whitespace) {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text
}

impl OfflineTranscriber for TinyasrRecognizer {
    fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
        self.decode(samples, tinyasr::DEFAULT_BEAM)
    }

    fn transcribe_partial(&self, samples: &[f32]) -> Result<String, SpeechError> {
        // `None`: longer than one pass can take; decode it in pieces like a recording.
        match self.start(samples, 1)?.preview() {
            Some(words) => Ok(join_words(words)),
            None => self.decode(samples, 1),
        }
    }

    fn steady_partials(&self) -> bool {
        true
    }

    fn set_hotwords(&self, hotwords: &[String]) {
        let next = if hotwords.is_empty() { None } else { Some(hotwords.to_vec()) };
        *self.hotwords.lock().unwrap() = next;
    }
}

/// The `.tzf` model in a TinyASR install directory, which holds exactly one.
pub fn find_tzf(dir: &Path) -> Option<PathBuf> {
    let mut found = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("tzf")));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Resolves the catalog files a TinyASR entry needs from an install directory.
pub fn paths_from_dir(dir: &Path) -> Option<TinyasrPaths> {
    Some(TinyasrPaths { tzf: find_tzf(dir)?, vad: dir.join("silero_vad.onnx") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pack_file_is_found_in_its_directory() {
        let dir = std::env::temp_dir().join(format!("kiku-tinyasr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fr-de.tzf.gz"), b"x").unwrap();
        assert!(paths_from_dir(&dir).is_none());
        std::fs::write(dir.join("fr-de.tzf"), b"x").unwrap();
        let paths = paths_from_dir(&dir).unwrap();
        assert_eq!(paths.tzf, dir.join("fr-de.tzf"));
        assert_eq!(paths.vad, dir.join("silero_vad.onnx"));
        std::fs::remove_dir_all(&dir).unwrap();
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
