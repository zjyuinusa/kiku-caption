//! Streaming (online) transducer recognition: NVIDIA Nemotron 3.5 ASR streaming (560 ms chunks,
//! Japanese) and X-ASR zh-en streaming (Zipformer, 160 ms chunks, Chinese). Audio is fed while it
//! is spoken and the text grows chunk by chunk.

use crate::ffi::{self, OnlineRecognizerConfig};
use crate::hotwords::HotwordEncoder;
use crate::runtime::{Guard, c_string, model_path, sample_count};
use crate::{SAMPLE_RATE, SherpaError, SherpaRuntime};
use kiku_speech::{OfflineTranscriber, RecognizerStream, SpeechError};
use std::ffi::{CString, c_char};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

/// Silence fed after the last sample of an utterance so the model's right context sees an end
/// (the Nemotron 560 ms export needs about two chunks; `asr-bench/streaming/compare_ja.py`). For
/// X-ASR 160 ms, 0.6 s lost words (meeting CER 4.07% -> 5.19%) and 2.0 s changed nothing
/// (`asr-bench/streaming/hotwords_xasr.py`).
pub const TAIL_PADDING_SECONDS: f32 = 1.2;

/// Silence fed before a whole buffer in [`OnlineRecognizer::transcribe`]. A stream that starts
/// right at the first syllable loses it ("深堀エム" came out as "深堀の"); live streams start
/// 0.5 s before the speech onset instead. On 136_5min file transcription (23 VAD segments) this
/// moved CER from 18.77% to 17.08%, and with the long-speech splitter from 19.93% to 17.03%; for
/// X-ASR on exact VAD segments, meeting 5.00% -> 4.63% and ASCEND 27.27% -> 24.78%.
pub const LEAD_PADDING_SECONDS: f32 = 0.5;

#[derive(Debug, Clone, PartialEq)]
pub struct OnlineModelConfig {
    pub encoder: PathBuf,
    pub decoder: PathBuf,
    pub joiner: PathBuf,
    pub tokens: PathBuf,
    pub num_threads: i32,
    /// Per-stream `language` option (`ja`, `en`, `auto`, ...) for multilingual models.
    pub language: Option<String>,
    /// Decode with modified beam search so the terms from [`OnlineRecognizer::set_hotwords`] bias
    /// recognition; greedy otherwise.
    pub hotwords: bool,
    /// Boost per hotword token for terms without their own `:score`.
    pub hotword_score: f32,
    /// How dictionary terms become token sequences.
    pub hotword_spelling: HotwordSpelling,
}

/// How a streaming model's hotwords are cut over its `tokens.txt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotwordSpelling {
    /// One character per token, as written and in lower case (Nemotron: pieces without a word
    /// marker, read by sherpa-onnx as `cjkchar`; [`HotwordEncoder::encode_chars`]).
    Characters,
    /// The fewest word-marked pieces (Zipformer models such as X-ASR, whose Chinese tokens are
    /// `▁`-marked single characters; [`HotwordEncoder::encode`], as for the offline transducers).
    Pieces,
    /// The model's own SentencePiece BPE cut, word by word (Nemotron English, which ships no
    /// `bpe.vocab`; [`HotwordEncoder::encode_bpe`]).
    BpeMerges,
}

impl OnlineModelConfig {
    pub fn new(encoder: PathBuf, decoder: PathBuf, joiner: PathBuf, tokens: PathBuf, num_threads: i32) -> Self {
        Self {
            encoder,
            decoder,
            joiner,
            tokens,
            num_threads,
            language: None,
            hotwords: false,
            hotword_score: crate::DEFAULT_HOTWORD_SCORE,
            hotword_spelling: HotwordSpelling::Pieces,
        }
    }
}

/// A streaming recognizer. `Send + Sync`: the native recognizer is immutable after creation and
/// every utterance decodes its own stream ([`OnlineStream`], one thread at a time).
pub struct OnlineRecognizer {
    inner: Arc<Inner>,
}

struct Inner {
    rt: Arc<SherpaRuntime>,
    handle: *const ffi::OnlineRecognizer,
    language: Option<CString>,
    encoder: Option<HotwordEncoder>,
    spelling: HotwordSpelling,
    hotwords: RwLock<Option<CString>>,
}

// SAFETY: see `OnlineRecognizer`; the handle is only freed in `Drop`, which runs once.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: created in `OnlineRecognizer::new`, freed exactly once, after every stream (each
        // stream holds an `Arc<Inner>`).
        unsafe { (self.rt.api.destroy_online_recognizer)(self.handle) };
    }
}

/// The C strings a config points into; must outlive the create call.
struct Strings {
    encoder: CString,
    decoder: CString,
    joiner: CString,
    tokens: CString,
    provider: CString,
    decoding_method: CString,
}

impl Strings {
    fn new(cfg: &OnlineModelConfig) -> Result<Self, SherpaError> {
        Ok(Self {
            encoder: model_path(&cfg.encoder)?,
            decoder: model_path(&cfg.decoder)?,
            joiner: model_path(&cfg.joiner)?,
            tokens: model_path(&cfg.tokens)?,
            provider: c"cpu".into(),
            decoding_method: if cfg.hotwords { c"modified_beam_search".into() } else { c"greedy_search".into() },
        })
    }
}

/// Zero means "default" in the C API: 80-dim fbank (NeMo models read theirs from the model),
/// `cjkchar` modeling unit, no endpointing — the same as the Python `from_transducer` defaults.
fn recognizer_config(strings: &Strings, cfg: &OnlineModelConfig) -> OnlineRecognizerConfig {
    // SAFETY: all-zero is valid for this plain C struct (NULL pointers / 0 = defaults).
    let mut c: OnlineRecognizerConfig = unsafe { std::mem::zeroed() };
    c.feat_config.sample_rate = SAMPLE_RATE as i32;
    c.feat_config.feature_dim = 80;
    let m = &mut c.model_config;
    m.transducer.encoder = strings.encoder.as_ptr();
    m.transducer.decoder = strings.decoder.as_ptr();
    m.transducer.joiner = strings.joiner.as_ptr();
    m.tokens = strings.tokens.as_ptr();
    m.num_threads = cfg.num_threads.max(1);
    m.provider = strings.provider.as_ptr();
    c.decoding_method = strings.decoding_method.as_ptr();
    c.max_active_paths = 4;
    c.hotwords_score = cfg.hotword_score;
    c
}

impl OnlineRecognizer {
    /// Loads the model (seconds for a 0.6B int8 model). Blocking.
    pub fn new(rt: &Arc<SherpaRuntime>, cfg: &OnlineModelConfig) -> Result<Self, SherpaError> {
        let strings = Strings::new(cfg)?;
        let language = match cfg.language.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
            Some(l) => Some(CString::new(l).map_err(|_| SherpaError::InvalidInput(format!("language {l:?}")))?),
            None => None,
        };
        let encoder = if cfg.hotwords { Some(HotwordEncoder::load(&cfg.tokens)?) } else { None };
        let config = recognizer_config(&strings, cfg);
        // SAFETY: `config` and the strings it points to are alive for the call; sherpa copies them.
        let handle = unsafe { (rt.api.create_online_recognizer)(&config) };
        if handle.is_null() {
            return Err(SherpaError::ModelLoadFailed { kind: "streaming transducer", path: cfg.encoder.clone() });
        }
        let spelling = cfg.hotword_spelling;
        Ok(Self { inner: Arc::new(Inner { rt: rt.clone(), handle, language, encoder, spelling, hotwords: RwLock::new(None) }) })
    }

    /// True when this recognizer was created for hotword decoding.
    pub fn uses_hotwords(&self) -> bool {
        self.inner.encoder.is_some()
    }

    /// Replaces the hotword list (dictionary lines, `term` or `term :score`) of streams opened
    /// from now on. Returns the number of token sequences (0 when decoding greedily).
    pub fn set_hotwords<S: AsRef<str>>(&self, lines: &[S]) -> usize {
        let Some(encoder) = &self.inner.encoder else { return 0 };
        let encoded = match self.inner.spelling {
            HotwordSpelling::Characters => encoder.encode_chars(lines),
            HotwordSpelling::Pieces => encoder.encode(lines),
            HotwordSpelling::BpeMerges => encoder.encode_bpe(lines),
        };
        if !encoded.skipped.is_empty() {
            tracing::warn!(count = encoded.skipped.len(), "hotwords that the model cannot spell were skipped");
        }
        let text = (!encoded.text.is_empty()).then(|| CString::new(encoded.text).ok()).flatten();
        *self.inner.hotwords.write().unwrap_or_else(|e| e.into_inner()) = text;
        encoded.sequences
    }

    /// Starts one utterance.
    pub fn stream(&self) -> Result<OnlineStream, SherpaError> {
        let inner = &self.inner;
        let api = &inner.rt.api;
        let handle = {
            let hotwords = inner.hotwords.read().unwrap_or_else(|e| e.into_inner());
            // SAFETY: `inner.handle` is a live recognizer; sherpa copies the hotword text.
            match hotwords.as_ref() {
                Some(h) => unsafe { (api.create_online_stream_with_hotwords)(inner.handle, h.as_ptr()) },
                None => unsafe { (api.create_online_stream)(inner.handle) },
            }
        };
        if handle.is_null() {
            return Err(SherpaError::DecodeFailed("could not create a stream".into()));
        }
        if let Some(language) = &inner.language {
            // SAFETY: live stream; sherpa copies both strings.
            unsafe { (api.online_stream_set_option)(handle, c"language".as_ptr(), language.as_ptr()) };
        }
        Ok(OnlineStream { inner: inner.clone(), handle, finished: false })
    }

    /// Recognizes one complete buffer as a single utterance, after [`LEAD_PADDING_SECONDS`] of
    /// silence. Blocking, CPU-bound.
    pub fn transcribe(&self, samples: &[f32]) -> Result<String, SherpaError> {
        if samples.is_empty() {
            return Ok(String::new());
        }
        let mut stream = self.stream()?;
        stream.accept(&vec![0.0f32; (LEAD_PADDING_SECONDS * SAMPLE_RATE as f32) as usize])?;
        stream.accept(samples)?;
        stream.finish()
    }
}

/// One utterance of an [`OnlineRecognizer`]. `Send` (used by one thread at a time), not `Sync`.
pub struct OnlineStream {
    inner: Arc<Inner>,
    handle: *const ffi::OnlineStream,
    finished: bool,
}

// SAFETY: the stream is only touched through `&mut self` (or `&self` reads of the result), so one
// thread at a time; the recognizer it decodes on is `Sync`.
unsafe impl Send for OnlineStream {}

impl OnlineStream {
    /// Feeds 16 kHz mono samples and decodes every chunk that is ready. Returns the text so far.
    pub fn accept(&mut self, samples: &[f32]) -> Result<String, SherpaError> {
        if self.finished {
            return Err(SherpaError::InvalidInput("the utterance has already ended".into()));
        }
        if !samples.is_empty() {
            let n = sample_count(samples.len())?;
            // SAFETY: live stream; sherpa copies the samples.
            unsafe { (self.inner.rt.api.online_stream_accept_waveform)(self.handle, SAMPLE_RATE as i32, samples.as_ptr(), n) };
        }
        self.decode_ready();
        self.text()
    }

    /// Feeds [`TAIL_PADDING_SECONDS`] of silence, ends the input and decodes the rest. Returns the
    /// final text. Later calls return the same text.
    pub fn finish(&mut self) -> Result<String, SherpaError> {
        if !self.finished {
            let tail = vec![0.0f32; (TAIL_PADDING_SECONDS * SAMPLE_RATE as f32) as usize];
            let api = &self.inner.rt.api;
            // SAFETY: live stream; sherpa copies the samples.
            unsafe {
                (api.online_stream_accept_waveform)(self.handle, SAMPLE_RATE as i32, tail.as_ptr(), tail.len() as i32);
                (api.online_stream_input_finished)(self.handle);
            }
            self.finished = true;
            self.decode_ready();
        }
        self.text()
    }

    fn decode_ready(&mut self) {
        let api = &self.inner.rt.api;
        // SAFETY: live recognizer and stream.
        while unsafe { (api.is_online_stream_ready)(self.inner.handle, self.handle) } != 0 {
            unsafe { (api.decode_online_stream)(self.inner.handle, self.handle) };
        }
    }

    /// The tokens decoded so far with their emission times (seconds from the first sample fed).
    pub fn token_times(&self) -> Vec<(String, f32)> {
        let api = &self.inner.rt.api;
        // SAFETY: live recognizer and stream; the result is freed by the guard; `tokens_arr` and
        // `timestamps` hold `count` entries when not null.
        let result = unsafe { (api.get_online_stream_result)(self.inner.handle, self.handle) };
        if result.is_null() {
            return Vec::new();
        }
        let _guard = Guard(|| unsafe { (api.destroy_online_recognizer_result)(result) });
        let r = unsafe { &*result };
        if r.count <= 0 || r.tokens_arr.is_null() || r.timestamps.is_null() {
            return Vec::new();
        }
        (0..r.count as usize)
            .map(|i| unsafe { (c_string(*r.tokens_arr.add(i)), *r.timestamps.add(i)) })
            .collect()
    }

    /// The text decoded so far.
    pub fn text(&self) -> Result<String, SherpaError> {
        let api = &self.inner.rt.api;
        // SAFETY: live recognizer and stream; the result is freed by the guard.
        let result = unsafe { (api.get_online_stream_result)(self.inner.handle, self.handle) };
        if result.is_null() {
            return Err(SherpaError::DecodeFailed("no result".into()));
        }
        let _guard = Guard(|| unsafe { (api.destroy_online_recognizer_result)(result) });
        let text: *const c_char = unsafe { (*result).text };
        Ok(crate::offline::tidy_spaces(unsafe { c_string(text) }.trim()))
    }
}

impl Drop for OnlineStream {
    fn drop(&mut self) {
        // SAFETY: created in `OnlineRecognizer::stream`, freed exactly once, before the recognizer
        // (this stream holds an `Arc` of it).
        unsafe { (self.inner.rt.api.destroy_online_stream)(self.handle) };
    }
}

impl RecognizerStream for OnlineStream {
    fn accept(&mut self, samples: &[f32]) -> Result<String, SpeechError> {
        OnlineStream::accept(self, samples).map_err(Into::into)
    }

    fn finish(&mut self) -> Result<String, SpeechError> {
        OnlineStream::finish(self).map_err(Into::into)
    }

    fn token_times(&self) -> Vec<(String, f32)> {
        OnlineStream::token_times(self)
    }
}

impl OfflineTranscriber for OnlineRecognizer {
    fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
        OnlineRecognizer::transcribe(self, samples).map_err(Into::into)
    }

    fn set_hotwords(&self, hotwords: &[String]) {
        OnlineRecognizer::set_hotwords(self, hotwords);
    }

    fn is_streaming(&self) -> bool {
        true
    }

    fn open_stream(&self) -> Result<Box<dyn RecognizerStream>, SpeechError> {
        Ok(Box::new(self.stream()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    fn config(dir: &tempfile::TempDir) -> OnlineModelConfig {
        let file = |name: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, b"x").unwrap();
            p
        };
        OnlineModelConfig::new(file("encoder.int8.onnx"), file("decoder.int8.onnx"), file("joiner.int8.onnx"), file("tokens.txt"), 4)
    }

    fn s(p: *const c_char) -> String {
        unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string()
    }

    #[test]
    fn transducer_config_is_greedy_16k_with_c_api_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config(&dir);
        let strings = Strings::new(&cfg).unwrap();
        let c = recognizer_config(&strings, &cfg);
        assert_eq!((c.feat_config.sample_rate, c.feat_config.feature_dim), (16_000, 80));
        assert_eq!(s(c.decoding_method), "greedy_search");
        assert!(s(c.model_config.transducer.encoder).ends_with("encoder.int8.onnx"));
        assert!(s(c.model_config.transducer.joiner).ends_with("joiner.int8.onnx"));
        assert_eq!(s(c.model_config.provider), "cpu");
        assert_eq!(c.model_config.num_threads, 4);
        assert!(c.model_config.model_type.is_null() && c.model_config.modeling_unit.is_null());
        assert!(c.hotwords_file.is_null() && c.hotwords_buf.is_null() && c.enable_endpoint == 0);
    }

    #[test]
    fn hotwords_switch_to_modified_beam_search() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&dir);
        cfg.hotwords = true;
        cfg.hotword_score = 2.0;
        let strings = Strings::new(&cfg).unwrap();
        let c = recognizer_config(&strings, &cfg);
        assert_eq!(s(c.decoding_method), "modified_beam_search");
        assert_eq!((c.max_active_paths, c.hotwords_score), (4, 2.0));
    }

    #[test]
    fn a_missing_file_is_model_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&dir);
        cfg.joiner.set_file_name("nope.onnx");
        assert_eq!(Strings::new(&cfg).err().unwrap().code(), "model_not_found");
    }
}
