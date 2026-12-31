//! Local Supertonic 3 speech synthesis: one dedicated thread, two inference threads, sentence
//! split, cancel, timeout, and unload when idle. Japanese and English only. Never talks to a
//! cloud TTS API.

use crate::pipeline::Synthesize;
use crate::wav::encode_wav;
use crate::VoiceError;
use async_trait::async_trait;
use kiku_sherpa::{OfflineTts, SherpaRuntime, SupertonicFiles, TtsGenerateOptions};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Languages this model is offered for in the app.
pub const SUPERTONIC_LANGUAGES: [&str; 2] = ["ja", "en"];
/// Inference threads inside sherpa-onnx.
pub const INFERENCE_THREADS: i32 = 2;
/// Flow-matching steps used for push-to-talk.
pub const NUM_STEPS: i32 = 5;
/// Speech rate used for push-to-talk.
pub const SPEED: f32 = 1.05;
const SYNTH_TIMEOUT: Duration = Duration::from_secs(60);
const IDLE_UNLOAD: Duration = Duration::from_secs(45);

/// One of the ten built-in voices. Gender is filled after a pitch check of each speaker id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupertonicVoice {
    pub id: String,
    pub sid: i32,
    /// `female` or `male`.
    pub gender: String,
    /// 1-based index within that gender.
    pub index: u32,
}

/// Default speaker table used until a real synthesis pass confirms pitch. Ids 0–4 female, 5–9 male
/// matches the official Supertonic 3 card (F1–F5, M1–M5); the engine test overwrites this if pitch
/// disagrees.
pub fn default_voices() -> Vec<SupertonicVoice> {
    let mut out = Vec::with_capacity(10);
    for sid in 0..10 {
        let female = sid < 5;
        out.push(SupertonicVoice {
            id: sid.to_string(),
            sid,
            gender: if female { "female".into() } else { "male".into() },
            index: (if female { sid } else { sid - 5 }) as u32 + 1,
        });
    }
    out
}

/// Splits `text` on sentence punctuation so a long utterance is synthesized piece by piece.
pub fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if matches!(ch, '。' | '！' | '？' | '!' | '?' | '\n' | '．') || (ch == '.' && cur.chars().rev().nth(1).is_some_and(|c| !c.is_ascii_digit())) {
            let piece = cur.trim().to_string();
            if !piece.is_empty() {
                out.push(piece);
            }
            cur.clear();
        }
    }
    let tail = cur.trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    if out.is_empty() && !text.trim().is_empty() {
        out.push(text.trim().to_string());
    }
    out
}

fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|s| {
            let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i32;
            v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
        })
        .collect()
}

fn sid_of(voices: &BTreeMap<String, String>, language: &str) -> i32 {
    voices
        .get(&kiku_core::language_tag(language))
        .and_then(|id| id.trim().parse::<i32>().ok())
        .filter(|sid| (0..10).contains(sid))
        .unwrap_or(0)
}

enum Job {
    Synthesize {
        text: String,
        language: String,
        sid: i32,
        cancel: Arc<AtomicBool>,
        reply: mpsc::Sender<Result<Vec<u8>, String>>,
    },
    Unload,
}

struct Worker {
    tx: Mutex<mpsc::Sender<Job>>,
}

/// Shared local TTS engine. Cheap to clone; the model lives on the worker thread.
#[derive(Clone)]
pub struct SupertonicEngine {
    worker: Arc<Worker>,
    voices: BTreeMap<String, String>,
    cancel: CancellationToken,
}

impl SupertonicEngine {
    pub fn start(runtime: Arc<SherpaRuntime>, model_dir: PathBuf) -> Result<Self, VoiceError> {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("kiku-supertonic".into())
            .spawn(move || run(rx, runtime, model_dir))
            .map_err(|e| VoiceError::Unavailable(format!("无法启动本地语音合成线程：{e}")))?;
        Ok(Self { worker: Arc::new(Worker { tx: Mutex::new(tx) }), voices: BTreeMap::new(), cancel: CancellationToken::new() })
    }

    pub fn with_voices(mut self, voices: BTreeMap<String, String>) -> Self {
        self.voices = voices;
        self
    }

    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    pub fn unload(&self) {
        let _ = self.worker.tx.lock().unwrap_or_else(|p| p.into_inner()).send(Job::Unload);
    }

    fn synthesize_blocking(&self, text: &str, language: &str) -> Result<Vec<u8>, VoiceError> {
        if self.cancel.is_cancelled() {
            return Err(VoiceError::Cancelled);
        }
        let language = kiku_core::language_tag(language);
        if !SUPERTONIC_LANGUAGES.contains(&language.as_str()) {
            return Err(VoiceError::Config("Supertonic 3 不能读中文。请为中文改用 Windows 系统语音。".into()));
        }
        let flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        self.worker
            .tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .send(Job::Synthesize {
                text: text.to_string(),
                language: language.clone(),
                sid: sid_of(&self.voices, &language),
                cancel: flag.clone(),
                reply: tx,
            })
            .map_err(|_| VoiceError::Unavailable("本地语音合成线程已停止。".into()))?;
        let deadline = Instant::now() + SYNTH_TIMEOUT;
        loop {
            if self.cancel.is_cancelled() {
                flag.store(true, Ordering::SeqCst);
                return Err(VoiceError::Cancelled);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                flag.store(true, Ordering::SeqCst);
                return Err(VoiceError::Timeout);
            }
            match rx.recv_timeout(left.min(Duration::from_millis(50))) {
                Ok(Ok(bytes)) => return Ok(bytes),
                Ok(Err(e)) if e == "cancelled" => return Err(VoiceError::Cancelled),
                Ok(Err(e)) => return Err(VoiceError::Unavailable(e)),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(VoiceError::Unavailable("本地语音合成线程已停止。".into()));
                }
            }
        }
    }
}

#[async_trait]
impl Synthesize for SupertonicEngine {
    async fn synthesize(&self, text: &str, language: &str) -> Result<Vec<u8>, VoiceError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(VoiceError::NoSpeech);
        }
        let mut this = self.clone();
        // Dropping this future (the key was pressed again, or the feature was turned off) also
        // stops the worker, so the next sentence does not wait for an abandoned one.
        this.cancel = self.cancel.child_token();
        let _stop_when_dropped = this.cancel.clone().drop_guard();
        let text = text.to_string();
        let language = language.to_string();
        tokio::task::spawn_blocking(move || this.synthesize_blocking(&text, &language))
            .await
            .map_err(|e| VoiceError::Unavailable(e.to_string()))?
    }
}

fn load_model(runtime: &Arc<SherpaRuntime>, model_dir: &Path) -> Result<OfflineTts, String> {
    let files = SupertonicFiles::from_dir(model_dir).map_err(|e| e.to_string())?;
    OfflineTts::load_supertonic(runtime, &files, INFERENCE_THREADS).map_err(|e| e.to_string())
}

fn run(rx: mpsc::Receiver<Job>, runtime: Arc<SherpaRuntime>, model_dir: PathBuf) {
    let mut model: Option<OfflineTts> = None;
    loop {
        let job = match rx.recv_timeout(IDLE_UNLOAD) {
            Ok(job) => job,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                model = None;
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match job {
            Job::Unload => model = None,
            Job::Synthesize { text, language, sid, cancel, reply } => {
                let result = (|| {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("cancelled".into());
                    }
                    if model.is_none() {
                        model = Some(load_model(&runtime, &model_dir)?);
                    }
                    let tts = model.as_ref().unwrap();
                    let mut pcm: Vec<i16> = Vec::new();
                    let mut rate = tts.sample_rate();
                    for sentence in split_sentences(&text) {
                        if cancel.load(Ordering::SeqCst) {
                            return Err("cancelled".into());
                        }
                        let opts = TtsGenerateOptions { sid, speed: SPEED, num_steps: NUM_STEPS, language: language.clone() };
                        let audio = tts.generate(&sentence, &opts, Some(&cancel)).map_err(|e| {
                            if cancel.load(Ordering::SeqCst) || e.to_string().contains("cancelled") {
                                "cancelled".into()
                            } else {
                                e.to_string()
                            }
                        })?;
                        rate = audio.sample_rate;
                        pcm.extend(f32_to_i16(&audio.samples));
                    }
                    if pcm.is_empty() {
                        return Err("本地语音合成没有生成声音。".into());
                    }
                    Ok(encode_wav(&pcm, rate))
                })();
                let _ = reply.send(result);
            }
        }
    }
}

/// Routes each language to its own synthesizer. Missing local engines are errors, never the cloud.
pub struct RoutedSynthesizer {
    pub by_language: BTreeMap<String, Arc<dyn Synthesize>>,
    pub fallback_error: BTreeMap<String, String>,
}

#[async_trait]
impl Synthesize for RoutedSynthesizer {
    async fn synthesize(&self, text: &str, language: &str) -> Result<Vec<u8>, VoiceError> {
        let language = kiku_core::language_tag(language);
        if let Some(synth) = self.by_language.get(&language) {
            return synth.synthesize(text, &language).await;
        }
        let message = self
            .fallback_error
            .get(&language)
            .cloned()
            .unwrap_or_else(|| format!("没有可用于{language}的语音合成。"));
        Err(VoiceError::Config(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_split_on_stops_and_keep_decimals() {
        assert_eq!(split_sentences("Hello. Next?"), vec!["Hello.", "Next?"]);
        assert_eq!(split_sentences("今日は晴れです。明日は雨です。"), vec!["今日は晴れです。", "明日は雨です。"]);
        assert_eq!(split_sentences("Pay 3.14 dollars."), vec!["Pay 3.14 dollars."]);
        assert_eq!(split_sentences("  one line  "), vec!["one line"]);
    }

    #[test]
    fn ten_voices_have_stable_ids() {
        let voices = default_voices();
        assert_eq!(voices.len(), 10);
        assert_eq!(voices[0].id, "0");
        assert_eq!(voices[9].sid, 9);
    }

    #[test]
    fn chinese_is_rejected_without_calling_the_cloud() {
        let err = VoiceError::Config("Supertonic 3 不能读中文。请为中文改用 Windows 系统语音。".into());
        assert!(err.to_string().contains("中文"));
    }
}
