//! Offline speech synthesis through sherpa-onnx (Supertonic).
//!
//! [`OfflineTts`] is `Send` but not `Sync`: generation mutates the native engine, so one dedicated
//! thread owns it. The progress callback can stop generation early (cancel).

use crate::ffi;
use crate::runtime::model_path;
use crate::{SherpaError, SherpaRuntime};
use std::ffi::{CString, c_float, c_void};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Files the Supertonic 3 sherpa-onnx export needs, in catalog order.
pub const SUPERTONIC_FILES: [&str; 7] = [
    "duration_predictor.int8.onnx",
    "text_encoder.int8.onnx",
    "vector_estimator.int8.onnx",
    "vocoder.int8.onnx",
    "tts.json",
    "unicode_indexer.bin",
    "voice.bin",
];

/// Paths of the seven Supertonic files inside an install directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupertonicFiles {
    pub duration_predictor: PathBuf,
    pub text_encoder: PathBuf,
    pub vector_estimator: PathBuf,
    pub vocoder: PathBuf,
    pub tts_json: PathBuf,
    pub unicode_indexer: PathBuf,
    pub voice_style: PathBuf,
}

impl SupertonicFiles {
    /// Resolves the seven files under `dir`. Fails with `model_not_found` when one is missing.
    pub fn from_dir(dir: &Path) -> Result<Self, SherpaError> {
        let file = |name: &str| {
            let path = dir.join(name);
            if path.is_file() {
                Ok(path)
            } else {
                Err(SherpaError::ModelNotFound(path))
            }
        };
        Ok(Self {
            duration_predictor: file(SUPERTONIC_FILES[0])?,
            text_encoder: file(SUPERTONIC_FILES[1])?,
            vector_estimator: file(SUPERTONIC_FILES[2])?,
            vocoder: file(SUPERTONIC_FILES[3])?,
            tts_json: file(SUPERTONIC_FILES[4])?,
            unicode_indexer: file(SUPERTONIC_FILES[5])?,
            voice_style: file(SUPERTONIC_FILES[6])?,
        })
    }
}

/// Generation-time options. Defaults match the measured push-to-talk settings: 5 steps, speed 1.05.
#[derive(Debug, Clone, PartialEq)]
pub struct TtsGenerateOptions {
    pub sid: i32,
    pub speed: f32,
    pub num_steps: i32,
    /// ISO 639-1 code passed as `extra.lang` (`ja` / `en`).
    pub language: String,
}

impl Default for TtsGenerateOptions {
    fn default() -> Self {
        Self { sid: 0, speed: 1.05, num_steps: 5, language: "en".into() }
    }
}

/// Mono PCM in `[-1, 1]` plus the model's sample rate (44.1 kHz for Supertonic 3).
#[derive(Debug, Clone, PartialEq)]
pub struct TtsAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// A loaded offline TTS engine.
///
/// `Send` but not `Sync`: the native handle is used from one thread at a time.
pub struct OfflineTts {
    rt: Arc<SherpaRuntime>,
    handle: *const ffi::OfflineTts,
    sample_rate: u32,
    num_speakers: i32,
}

// SAFETY: the handle has no thread affinity; `&self` is only used from the owning thread.
unsafe impl Send for OfflineTts {}

const TTS_UNAVAILABLE: &str =
    "当前的 sherpa-onnx 运行库不能合成语音。请重新运行 scripts/fetch-sherpa-onnx.sh 安装带语音合成的 2.0.4。";

struct HeldPaths {
    duration_predictor: CString,
    text_encoder: CString,
    vector_estimator: CString,
    vocoder: CString,
    tts_json: CString,
    unicode_indexer: CString,
    voice_style: CString,
    provider: CString,
}

fn hold_paths(files: &SupertonicFiles) -> Result<HeldPaths, SherpaError> {
    Ok(HeldPaths {
        duration_predictor: model_path(&files.duration_predictor)?,
        text_encoder: model_path(&files.text_encoder)?,
        vector_estimator: model_path(&files.vector_estimator)?,
        vocoder: model_path(&files.vocoder)?,
        tts_json: model_path(&files.tts_json)?,
        unicode_indexer: model_path(&files.unicode_indexer)?,
        voice_style: model_path(&files.voice_style)?,
        provider: c"cpu".into(),
    })
}

fn tts_config(paths: &HeldPaths, num_threads: i32) -> ffi::OfflineTtsConfig {
    // SAFETY: all-zero is valid for this plain C struct (NULL pointers / 0 = defaults).
    let mut c: ffi::OfflineTtsConfig = unsafe { std::mem::zeroed() };
    c.model.supertonic.duration_predictor = paths.duration_predictor.as_ptr();
    c.model.supertonic.text_encoder = paths.text_encoder.as_ptr();
    c.model.supertonic.vector_estimator = paths.vector_estimator.as_ptr();
    c.model.supertonic.vocoder = paths.vocoder.as_ptr();
    c.model.supertonic.tts_json = paths.tts_json.as_ptr();
    c.model.supertonic.unicode_indexer = paths.unicode_indexer.as_ptr();
    c.model.supertonic.voice_style = paths.voice_style.as_ptr();
    c.model.num_threads = num_threads.max(1);
    c.model.provider = paths.provider.as_ptr();
    c.max_num_sentences = 1;
    c
}

unsafe extern "C" fn stop_when_cancelled(_samples: *const c_float, _n: i32, _p: c_float, arg: *mut c_void) -> i32 {
    if arg.is_null() {
        return 1;
    }
    // SAFETY: `arg` is the `AtomicBool` the caller keeps alive for the duration of generate.
    let cancel = unsafe { &*(arg as *const AtomicBool) };
    if cancel.load(Ordering::SeqCst) { 0 } else { 1 }
}

impl OfflineTts {
    /// Loads Supertonic from `files` with `num_threads` inference threads (2 for this app).
    ///
    /// A no-TTS sherpa-onnx 2.0.4 library still exports the TTS symbols, but
    /// `SherpaOnnxCreateOfflineTts` returns NULL: that becomes [`SherpaError::TtsUnavailable`].
    pub fn load_supertonic(rt: &Arc<SherpaRuntime>, files: &SupertonicFiles, num_threads: i32) -> Result<Self, SherpaError> {
        let paths = hold_paths(files)?;
        let config = tts_config(&paths, num_threads);
        // SAFETY: `config` and its strings are alive for the call; sherpa copies them.
        let handle = unsafe { (rt.api.create_offline_tts)(&config) };
        if handle.is_null() {
            return Err(SherpaError::TtsUnavailable(TTS_UNAVAILABLE.into()));
        }
        let sample_rate = unsafe { (rt.api.offline_tts_sample_rate)(handle) };
        let num_speakers = unsafe { (rt.api.offline_tts_num_speakers)(handle) };
        let tts = Self {
            rt: rt.clone(),
            handle,
            sample_rate: sample_rate.max(0) as u32,
            num_speakers: num_speakers.max(0),
        };
        if tts.sample_rate == 0 {
            return Err(SherpaError::ModelLoadFailed { kind: "TTS", path: files.tts_json.clone() });
        }
        Ok(tts)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn num_speakers(&self) -> i32 {
        self.num_speakers
    }

    /// Synthesizes `text`. `cancel`, when set, is polled from the progress callback.
    pub fn generate(&self, text: &str, opts: &TtsGenerateOptions, cancel: Option<&AtomicBool>) -> Result<TtsAudio, SherpaError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(SherpaError::InvalidInput("empty text".into()));
        }
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(SherpaError::TtsFailed("cancelled".into()));
        }
        let text_c = CString::new(text).map_err(|_| SherpaError::InvalidInput("text contains a NUL byte".into()))?;
        let lang = opts.language.trim();
        let extra = if lang.is_empty() {
            None
        } else {
            let json = format!("{{\"lang\":\"{lang}\"}}");
            Some(CString::new(json).map_err(|_| SherpaError::InvalidInput("language contains a NUL byte".into()))?)
        };
        // SAFETY: all-zero is valid for this plain C struct.
        let mut cfg: ffi::GenerationConfig = unsafe { std::mem::zeroed() };
        cfg.sid = opts.sid.max(0);
        cfg.speed = if opts.speed.is_finite() && opts.speed > 0.0 { opts.speed } else { 1.05 };
        cfg.num_steps = if opts.num_steps > 0 { opts.num_steps } else { 5 };
        if let Some(extra) = extra.as_ref() {
            cfg.extra = extra.as_ptr();
        }
        let (callback, arg) = match cancel {
            Some(flag) => (Some(stop_when_cancelled as ffi::GeneratedAudioProgressCallbackWithArg), flag as *const AtomicBool as *mut c_void),
            None => (None, std::ptr::null_mut()),
        };
        // SAFETY: `text_c`, `cfg`, `extra` and `cancel` stay alive for the call.
        let audio = unsafe { (self.rt.api.offline_tts_generate_with_config)(self.handle, text_c.as_ptr(), &cfg, callback, arg) };
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            if !audio.is_null() {
                unsafe { (self.rt.api.destroy_offline_tts_generated_audio)(audio) };
            }
            return Err(SherpaError::TtsFailed("cancelled".into()));
        }
        if audio.is_null() {
            return Err(SherpaError::TtsFailed("the TTS engine returned no audio".into()));
        }
        // SAFETY: `audio` is a live GeneratedAudio owned by sherpa until destroy.
        let (samples, sample_rate) = unsafe {
            let view = &*audio;
            let n = view.n.max(0) as usize;
            let samples = if view.samples.is_null() || n == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(view.samples, n).to_vec()
            };
            let rate = if view.sample_rate > 0 { view.sample_rate as u32 } else { self.sample_rate };
            (samples, rate)
        };
        unsafe { (self.rt.api.destroy_offline_tts_generated_audio)(audio) };
        if samples.is_empty() {
            return Err(SherpaError::TtsFailed("the TTS engine returned empty audio".into()));
        }
        Ok(TtsAudio { samples, sample_rate })
    }
}

impl Drop for OfflineTts {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.rt.api.destroy_offline_tts)(self.handle) };
            self.handle = std::ptr::null();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_dir_requires_every_supertonic_file() {
        let dir = tempfile::tempdir().unwrap();
        let err = SupertonicFiles::from_dir(dir.path()).unwrap_err();
        assert_eq!(err.code(), "model_not_found");
        for name in SUPERTONIC_FILES {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let files = SupertonicFiles::from_dir(dir.path()).unwrap();
        assert!(files.voice_style.ends_with("voice.bin"));
        std::fs::remove_file(dir.path().join("tts.json")).unwrap();
        assert_eq!(SupertonicFiles::from_dir(dir.path()).unwrap_err().code(), "model_not_found");
    }

    #[test]
    fn default_options_are_the_measured_push_to_talk_settings() {
        let opts = TtsGenerateOptions::default();
        assert_eq!(opts.num_steps, 5);
        assert!((opts.speed - 1.05).abs() < f32::EPSILON);
        assert_eq!(opts.sid, 0);
    }

    #[test]
    fn tts_config_points_at_the_supertonic_fields() {
        let dir = tempfile::tempdir().unwrap();
        for name in SUPERTONIC_FILES {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let files = SupertonicFiles::from_dir(dir.path()).unwrap();
        let paths = hold_paths(&files).unwrap();
        let cfg = tts_config(&paths, 2);
        assert_eq!(cfg.model.num_threads, 2);
        assert!(!cfg.model.supertonic.duration_predictor.is_null());
        assert!(!cfg.model.supertonic.voice_style.is_null());
        assert!(cfg.model.vits.model.is_null());
        assert_eq!(cfg.max_num_sentences, 1);
    }
}
