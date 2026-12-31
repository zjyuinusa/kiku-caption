//! Windows system speech synthesis: WinRT `SpeechSynthesizer` plus SAPI desktop voices.
//!
//! Listing and synthesis run on one dedicated COM/WinRT thread. Jobs are cancellable and
//! time-limited. The synthesizer never talks to a cloud TTS API.

use crate::pipeline::Synthesize;
use crate::VoiceError;
use async_trait::async_trait;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Push-to-talk targets that can pick a system voice.
pub const TTS_LANGUAGES: [&str; 3] = ["zh", "ja", "en"];

const SYNTH_TIMEOUT: Duration = Duration::from_secs(20);
const LIST_TIMEOUT: Duration = Duration::from_secs(8);

/// Where a listed voice comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VoiceSource {
    WinRt,
    Sapi,
}

/// One installed system voice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemVoice {
    pub id: String,
    pub name: String,
    /// Short language code (`zh` / `ja` / `en`, or another tag).
    pub language: String,
    /// Original language tag from the engine (`zh-CN`, `en-US`, ...).
    pub locale: String,
    pub source: VoiceSource,
}

/// Maps a WinRT language tag or a SAPI LCID (decimal or hex) to a short code.
pub fn language_from_locale(locale: &str) -> String {
    let raw = locale.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Some(code) = lcid_language(raw) {
        return code;
    }
    kiku_core::language_tag(raw)
}

fn lcid_language(raw: &str) -> Option<String> {
    // SAPI stores the LCID as hex without a prefix (`804` = zh-CN, `409` = en-US).
    let hex = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")).unwrap_or(raw);
    if !(3..=4).contains(&hex.len()) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let lcid = u32::from_str_radix(hex, 16).ok()?;
    Some(match lcid & 0x3ff {
        0x04 => "zh".into(),
        0x09 => "en".into(),
        0x11 => "ja".into(),
        0x12 => "ko".into(),
        _ => format!("{lcid:x}"),
    })
}

/// Voices of one language, WinRT first, then SAPI, names A–Z.
pub fn voices_for<'a>(voices: &'a [SystemVoice], language: &str) -> Vec<&'a SystemVoice> {
    let want = kiku_core::language_tag(language);
    let mut out: Vec<&SystemVoice> = voices.iter().filter(|v| v.language == want).collect();
    out.sort_by(|a, b| match (a.source, b.source) {
        (VoiceSource::WinRt, VoiceSource::Sapi) => std::cmp::Ordering::Less,
        (VoiceSource::Sapi, VoiceSource::WinRt) => std::cmp::Ordering::Greater,
        _ => a.name.cmp(&b.name),
    });
    out
}

/// Languages that currently have at least one installed voice, in [`TTS_LANGUAGES`] order, then others.
pub fn installed_languages(voices: &[SystemVoice]) -> Vec<String> {
    let mut out = Vec::new();
    for code in TTS_LANGUAGES {
        if voices.iter().any(|v| v.language == code) {
            out.push(code.to_string());
        }
    }
    for v in voices {
        if !v.language.is_empty() && !out.iter().any(|c| c == &v.language) {
            out.push(v.language.clone());
        }
    }
    out
}

/// The voice to use: the stored id if it is still installed, else the first voice of that language.
pub fn pick_voice<'a>(voices: &'a [SystemVoice], language: &str, chosen: Option<&str>) -> Option<&'a SystemVoice> {
    let here = voices_for(voices, language);
    if let Some(id) = chosen.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(v) = here.iter().copied().find(|v| v.id == id) {
            return Some(v);
        }
    }
    here.first().copied()
}

/// Clear message when a language has no installed voice. Never suggests the cloud.
pub fn missing_voice_message(language: &str) -> String {
    match kiku_core::language_tag(language).as_str() {
        "ja" => "缺少日语语音。请在 Windows 语音设置中安装日语语音。".into(),
        "zh" => "缺少中文语音。请在 Windows 语音设置中安装中文语音。".into(),
        "en" => "缺少英语语音。请在 Windows 语音设置中安装英语语音。".into(),
        other => format!("缺少{other}语音。请在 Windows 语音设置中安装该语言的语音。"),
    }
}

/// Lists installed WinRT and SAPI voices. Empty when not Windows or listing failed.
pub fn list_voices() -> Result<Vec<SystemVoice>, VoiceError> {
    worker()?.list()
}

/// System-voice synthesizer. Missing voices are errors; there is no cloud fallback.
#[derive(Clone)]
pub struct WindowsSynthesizer {
    voices: BTreeMap<String, String>,
    cancel: CancellationToken,
}

impl WindowsSynthesizer {
    pub fn new(voices: BTreeMap<String, String>) -> Self {
        Self { voices, cancel: CancellationToken::new() }
    }

    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }
}

#[async_trait]
impl Synthesize for WindowsSynthesizer {
    async fn synthesize(&self, text: &str, language: &str) -> Result<Vec<u8>, VoiceError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(VoiceError::NoSpeech);
        }
        if self.cancel.is_cancelled() {
            return Err(VoiceError::Cancelled);
        }
        let language = kiku_core::language_tag(language);
        let chosen = self.voices.get(&language).cloned();
        let cancel = self.cancel.clone();
        let text = text.to_string();
        tokio::task::spawn_blocking(move || synthesize_blocking(&text, &language, chosen.as_deref(), &cancel))
            .await
            .map_err(|e| VoiceError::Unavailable(e.to_string()))?
    }
}

fn synthesize_blocking(text: &str, language: &str, chosen: Option<&str>, cancel: &CancellationToken) -> Result<Vec<u8>, VoiceError> {
    if cancel.is_cancelled() {
        return Err(VoiceError::Cancelled);
    }
    let voices = list_voices()?;
    let Some(voice) = pick_voice(&voices, language, chosen) else {
        return Err(VoiceError::Config(missing_voice_message(language)));
    };
    worker()?.synthesize(text, voice, cancel)
}

struct ComWorker {
    tx: Mutex<mpsc::Sender<Job>>,
}

enum Job {
    List { reply: mpsc::Sender<Result<Vec<SystemVoice>, String>> },
    Synthesize {
        text: String,
        voice: SystemVoice,
        cancel: Arc<AtomicBool>,
        reply: mpsc::Sender<Result<Vec<u8>, String>>,
    },
}

fn worker() -> Result<&'static ComWorker, VoiceError> {
    static WORKER: OnceLock<Result<ComWorker, String>> = OnceLock::new();
    match WORKER.get_or_init(ComWorker::start) {
        Ok(w) => Ok(w),
        Err(e) => Err(VoiceError::Unavailable(e.clone())),
    }
}

impl ComWorker {
    fn start() -> Result<Self, String> {
        if !cfg!(windows) {
            return Err("系统语音仅在 Windows 上可用。".into());
        }
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("kiku-windows-tts".into())
            .spawn(move || com_thread(rx))
            .map_err(|e| format!("无法启动系统语音线程：{e}"))?;
        Ok(Self { tx: Mutex::new(tx) })
    }

    fn list(&self) -> Result<Vec<SystemVoice>, VoiceError> {
        let (tx, rx) = mpsc::channel();
        self.send(Job::List { reply: tx })?;
        match rx.recv_timeout(LIST_TIMEOUT) {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(VoiceError::Unavailable(e)),
            Err(_) => Err(VoiceError::Timeout),
        }
    }

    fn synthesize(&self, text: &str, voice: &SystemVoice, cancel: &CancellationToken) -> Result<Vec<u8>, VoiceError> {
        let flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        self.send(Job::Synthesize { text: text.to_string(), voice: voice.clone(), cancel: flag.clone(), reply: tx })?;
        let deadline = Instant::now() + SYNTH_TIMEOUT;
        loop {
            if cancel.is_cancelled() {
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
                Ok(Err(e)) if e == "timeout" => return Err(VoiceError::Timeout),
                Ok(Err(e)) => return Err(VoiceError::Unavailable(e)),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(VoiceError::Unavailable("系统语音线程已停止。".into()));
                }
            }
        }
    }

    fn send(&self, job: Job) -> Result<(), VoiceError> {
        self.tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .send(job)
            .map_err(|_| VoiceError::Unavailable("系统语音线程已停止。".into()))
    }
}

fn com_thread(rx: mpsc::Receiver<Job>) {
    #[cfg(windows)]
    {
        if let Err(e) = init_com() {
            tracing::warn!(error = %e, "windows tts COM init failed");
        }
    }
    while let Ok(job) = rx.recv() {
        match job {
            Job::List { reply } => {
                let _ = reply.send(list_on_com_thread());
            }
            Job::Synthesize { text, voice, cancel, reply } => {
                let _ = reply.send(synth_on_com_thread(&text, &voice, &cancel));
            }
        }
    }
}

#[cfg(windows)]
fn init_com() -> Result<(), String> {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_SINGLETHREADED};
    unsafe {
        let _ = RoInitialize(RO_INIT_SINGLETHREADED);
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() && hr.0 != 0x80010106u32 as i32 {
            // RPC_E_CHANGED_MODE: already initialized differently; listing may still work.
            return Err(format!("COM 初始化失败（0x{:08X}）。", hr.0 as u32));
        }
    }
    Ok(())
}

fn list_on_com_thread() -> Result<Vec<SystemVoice>, String> {
    #[cfg(windows)]
    {
        let mut voices = Vec::new();
        match list_winrt() {
            Ok(v) => voices.extend(v),
            Err(e) => tracing::warn!(error = %e, "WinRT voice listing failed"),
        }
        match list_sapi() {
            Ok(v) => voices.extend(v),
            Err(e) => tracing::warn!(error = %e, "SAPI voice listing failed"),
        }
        voices.sort_by(|a, b| a.language.cmp(&b.language).then(a.name.cmp(&b.name)).then(a.id.cmp(&b.id)));
        voices.dedup_by(|a, b| a.id == b.id);
        Ok(voices)
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}

fn synth_on_com_thread(text: &str, voice: &SystemVoice, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        match voice.source {
            VoiceSource::WinRt => synth_winrt(text, &voice.id, cancel),
            VoiceSource::Sapi => synth_sapi(text, &voice.id, cancel),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (text, voice, cancel);
        Err("系统语音仅在 Windows 上可用。".into())
    }
}

#[cfg(windows)]
fn list_winrt() -> Result<Vec<SystemVoice>, String> {
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;
    let all = SpeechSynthesizer::AllVoices().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for i in 0..all.Size().map_err(|e| e.to_string())? {
        let v = all.GetAt(i).map_err(|e| e.to_string())?;
        let locale = v.Language().map_err(|e| e.to_string())?.to_string();
        out.push(SystemVoice {
            id: v.Id().map_err(|e| e.to_string())?.to_string(),
            name: v.DisplayName().map_err(|e| e.to_string())?.to_string(),
            language: language_from_locale(&locale),
            locale,
            source: VoiceSource::WinRt,
        });
    }
    Ok(out)
}

#[cfg(windows)]
fn list_sapi() -> Result<Vec<SystemVoice>, String> {
    use windows::Win32::Media::Speech::{ISpObjectTokenCategory, SpObjectTokenCategory, SPCAT_VOICES};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    unsafe {
        let cat: ISpObjectTokenCategory = CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        cat.SetId(SPCAT_VOICES, false).map_err(|e| e.to_string())?;
        let tokens = cat.EnumTokens(windows::core::PCWSTR::null(), windows::core::PCWSTR::null()).map_err(|e| e.to_string())?;
        let mut count = 0u32;
        tokens.GetCount(&mut count).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for i in 0..count {
            let token = tokens.Item(i).map_err(|e| e.to_string())?;
            let id = take_pwstr(token.GetId().map_err(|e| e.to_string())?);
            let name = sapi_attr(&token, "Name").unwrap_or_else(|| id.clone());
            let locale_raw = sapi_attr(&token, "Language").unwrap_or_default();
            let locale = lcid_to_locale(&locale_raw).unwrap_or(locale_raw.clone());
            out.push(SystemVoice {
                id,
                name,
                language: language_from_locale(&locale_raw),
                locale,
                source: VoiceSource::Sapi,
            });
        }
        Ok(out)
    }
}

#[cfg(windows)]
fn sapi_attr(token: &windows::Win32::Media::Speech::ISpObjectToken, key: &str) -> Option<String> {
    let sub: Vec<u16> = "Attributes".encode_utf16().chain(std::iter::once(0)).collect();
    let wide: Vec<u16> = key.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let attrs = token.OpenKey(windows::core::PCWSTR(sub.as_ptr())).ok()?;
        attrs.GetStringValue(windows::core::PCWSTR(wide.as_ptr())).ok().map(take_pwstr).filter(|s| !s.is_empty())
    }
}

#[cfg(windows)]
fn take_pwstr(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = unsafe { p.to_string().unwrap_or_default() };
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

fn lcid_to_locale(raw: &str) -> Option<String> {
    let lang = language_from_locale(raw);
    match lang.as_str() {
        "zh" => Some("zh-CN".into()),
        "en" => Some("en-US".into()),
        "ja" => Some("ja-JP".into()),
        _ => None,
    }
}

#[cfg(windows)]
fn synth_winrt(text: &str, voice_id: &str, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    use windows::core::HSTRING;
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;
    use windows::Storage::Streams::DataReader;

    let synth = SpeechSynthesizer::new().map_err(|e| e.to_string())?;
    let all = SpeechSynthesizer::AllVoices().map_err(|e| e.to_string())?;
    let mut found = None;
    for i in 0..all.Size().map_err(|e| e.to_string())? {
        let v = all.GetAt(i).map_err(|e| e.to_string())?;
        if v.Id().map_err(|e| e.to_string())? == voice_id {
            found = Some(v);
            break;
        }
    }
    let voice = found.ok_or_else(|| "所选系统语音已不可用。".to_string())?;
    synth.SetVoice(&voice).map_err(|e| e.to_string())?;
    let op = synth.SynthesizeTextToStreamAsync(&HSTRING::from(text)).map_err(|e| e.to_string())?;
    wait_winrt_operation(&op, cancel, SYNTH_TIMEOUT)?;
    let stream = op.join().map_err(|e| e.to_string())?;
    let size = stream.Size().map_err(|e| e.to_string())? as u32;
    if size == 0 {
        return Err("系统语音没有返回音频。".into());
    }
    let reader = DataReader::CreateDataReader(&stream).map_err(|e| e.to_string())?;
    let load = reader.LoadAsync(size).map_err(|e| e.to_string())?;
    wait_winrt_operation(&load, cancel, SYNTH_TIMEOUT)?;
    load.join().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).map_err(|e| e.to_string())?;
    let _ = synth.Close();
    Ok(buf)
}

#[cfg(windows)]
fn synth_sapi(text: &str, voice_id: &str, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Media::Speech::{
        ISpObjectToken, ISpObjectTokenCategory, ISpStream, ISpVoice, SpObjectTokenCategory, SpStream, SpVoice, SPCAT_VOICES,
        SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SPFM_CREATE_ALWAYS,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let wav_path = std::env::temp_dir().join(format!("kiku-sapi-{}.wav", uuid_like()));
    let wide_path: Vec<u16> = wav_path.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let wide_id: Vec<u16> = voice_id.encode_utf16().chain(std::iter::once(0)).collect();
    let wide_text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();

    let result = unsafe {
        (|| -> Result<Vec<u8>, String> {
            let cat: ISpObjectTokenCategory = CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
            cat.SetId(SPCAT_VOICES, false).map_err(|e| e.to_string())?;
            let tokens = cat.EnumTokens(PCWSTR::null(), PCWSTR::null()).map_err(|e| e.to_string())?;
            let mut count = 0u32;
            tokens.GetCount(&mut count).map_err(|e| e.to_string())?;
            let mut token: Option<ISpObjectToken> = None;
            for i in 0..count {
                let t = tokens.Item(i).map_err(|e| e.to_string())?;
                if take_pwstr(t.GetId().map_err(|e| e.to_string())?) == voice_id {
                    token = Some(t);
                    break;
                }
            }
            let token = token.ok_or_else(|| "所选系统语音已不可用。".to_string())?;
            let _ = wide_id;

            let voice: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
            voice.SetVoice(&token).map_err(|e| e.to_string())?;
            let stream: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
            // CREATE_ALWAYS needs an explicit PCM format; NULL/NULL is SPERR_UNSUPPORTED_FORMAT.
            let format_id = windows::core::GUID::from_u128(0xc31adbae_527f_4ff5_a230_f62bb61ff70c);
            let wfx = windows::Win32::Media::Audio::WAVEFORMATEX {
                wFormatTag: 1,
                nChannels: 1,
                nSamplesPerSec: 22_050,
                nAvgBytesPerSec: 44_100,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            stream
                .BindToFile(
                    PCWSTR(wide_path.as_ptr()),
                    SPFM_CREATE_ALWAYS,
                    Some(&format_id as *const _),
                    Some(&wfx as *const _),
                    0,
                )
                .map_err(|e| e.to_string())?;
            voice.SetOutput(&stream, true).map_err(|e| e.to_string())?;
            voice
                .Speak(PCWSTR(wide_text.as_ptr()), (SPF_ASYNC.0 | SPF_IS_NOT_XML.0) as u32, None)
                .map_err(|e| e.to_string())?;
            let done = voice.SpeakCompleteEvent();
            let deadline = Instant::now() + SYNTH_TIMEOUT;
            loop {
                if cancel.load(Ordering::SeqCst) {
                    let _ = voice.Speak(PCWSTR::null(), SPF_PURGEBEFORESPEAK.0 as u32, None);
                    return Err("cancelled".into());
                }
                if Instant::now() >= deadline {
                    let _ = voice.Speak(PCWSTR::null(), SPF_PURGEBEFORESPEAK.0 as u32, None);
                    return Err("timeout".into());
                }
                if wait_sapi_done(done, 50) {
                    break;
                }
            }
            stream.Close().map_err(|e| e.to_string())?;
            std::fs::read(&wav_path).map_err(|e| format!("无法读取合成音频：{e}"))
        })()
    };
    let _ = std::fs::remove_file(&wav_path);
    result
}

#[cfg(windows)]
fn wait_sapi_done(done: windows::Win32::Foundation::HANDLE, timeout_ms: u32) -> bool {
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjects, QS_ALLINPUT};
    let handles = [done];
    let wait = unsafe { MsgWaitForMultipleObjects(Some(&handles), false, timeout_ms, QS_ALLINPUT) };
    pump_sta_messages();
    wait == WAIT_OBJECT_0
}

#[cfg(windows)]
fn pump_sta_messages() {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE};
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(windows)]
fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{n:x}-{:x}", std::process::id())
}

#[cfg(windows)]
fn wait_winrt_operation<TResult>(
    op: &windows_future::IAsyncOperation<TResult>,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<(), String>
where
    TResult: windows::core::RuntimeType + 'static,
{
    use windows_future::AsyncStatus;
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = op.Cancel();
            return Err("cancelled".into());
        }
        match op.Status() {
            Ok(s) if s == AsyncStatus::Completed => return Ok(()),
            Ok(s) if s == AsyncStatus::Canceled => return Err("cancelled".into()),
            Ok(s) if s == AsyncStatus::Error => return Err("系统语音合成失败。".into()),
            Ok(_) => {}
            Err(e) => return Err(e.to_string()),
        }
        if Instant::now() >= deadline {
            let _ = op.Cancel();
            return Err("timeout".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(id: &str, name: &str, language: &str, source: VoiceSource) -> SystemVoice {
        SystemVoice { id: id.into(), name: name.into(), language: language.into(), locale: language.into(), source }
    }

    #[test]
    fn maps_winrt_tags_and_sapi_lcids() {
        assert_eq!(language_from_locale("zh-CN"), "zh");
        assert_eq!(language_from_locale("zh-Hans"), "zh");
        assert_eq!(language_from_locale("ja-JP"), "ja");
        assert_eq!(language_from_locale("en-US"), "en");
        assert_eq!(language_from_locale("804"), "zh");
        assert_eq!(language_from_locale("409"), "en");
        assert_eq!(language_from_locale("411"), "ja");
        assert_eq!(language_from_locale("0x409"), "en");
        assert_eq!(language_from_locale("0804"), "zh");
    }

    #[test]
    fn pick_voice_prefers_the_stored_id_then_the_first_winrt_voice() {
        let voices = vec![
            voice("sapi-zira", "Zira", "en", VoiceSource::Sapi),
            voice("win-huihui", "Huihui", "zh", VoiceSource::WinRt),
            voice("win-yaoyao", "Yaoyao", "zh", VoiceSource::WinRt),
        ];
        assert_eq!(pick_voice(&voices, "zh-CN", None).unwrap().id, "win-huihui");
        assert_eq!(pick_voice(&voices, "zh", Some("win-yaoyao")).unwrap().id, "win-yaoyao");
        assert_eq!(pick_voice(&voices, "en", Some("missing")).unwrap().id, "sapi-zira");
        assert!(pick_voice(&voices, "ja", None).is_none());
        assert_eq!(installed_languages(&voices), vec!["zh", "en"]);
    }

    #[test]
    fn missing_language_has_a_clear_message_and_no_cloud_hint() {
        let msg = missing_voice_message("ja");
        assert!(msg.contains("缺少日语语音"), "{msg}");
        assert!(!msg.to_lowercase().contains("api") && !msg.contains("云端") && !msg.contains("cloud"), "{msg}");
        assert!(missing_voice_message("en").contains("英语"));
    }

    #[cfg(windows)]
    #[test]
    fn lists_installed_windows_voices() {
        let voices = list_voices().expect("listing system voices");
        assert!(voices.iter().all(|v| !v.id.is_empty() && !v.language.is_empty()), "{voices:?}");
        for v in &voices {
            assert_eq!(v.language, language_from_locale(&v.locale), "{v:?}");
            assert!(!v.language.contains('-'), "{}", v.language);
        }
        let langs = installed_languages(&voices);
        // This development PC has Chinese WinRT voices and English SAPI Zira; Japanese is absent.
        if voices.iter().any(|v| v.locale.to_ascii_lowercase().starts_with("zh") || v.language == "zh") {
            assert!(langs.iter().any(|l| l == "zh"), "{langs:?}");
        }
        if voices.iter().any(|v| v.name.to_ascii_lowercase().contains("zira") || v.language == "en") {
            assert!(langs.iter().any(|l| l == "en"), "{langs:?}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn missing_japanese_does_not_fall_back_to_cloud() {
        let voices = list_voices().unwrap_or_default();
        if voices.iter().any(|v| v.language == "ja") {
            return;
        }
        let synth = WindowsSynthesizer::new(BTreeMap::new());
        let err = synth.synthesize("これはテストです。", "ja").await.unwrap_err();
        match err {
            VoiceError::Config(m) => {
                assert!(m.contains("缺少日语语音"), "{m}");
                assert!(!m.contains("API") && !m.contains("云端"), "{m}");
            }
            other => panic!("expected a missing-voice config error, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn synthesizes_an_installed_voice_to_wav() {
        let voices = list_voices().expect("listing");
        let Some(voice) = voices.iter().find(|v| v.language == "zh").or_else(|| voices.iter().find(|v| v.language == "en")).or(voices.first())
        else {
            return;
        };
        let phrase = match voice.language.as_str() {
            "zh" => "你好。",
            "ja" => "こんにちは。",
            _ => "Hello.",
        };
        let mut chosen = BTreeMap::new();
        chosen.insert(voice.language.clone(), voice.id.clone());
        let synth = WindowsSynthesizer::new(chosen);
        let wav = synth.synthesize(phrase, &voice.language).await.expect("synthesis");
        assert!(wav.len() > 44, "wav too small: {}", wav.len());
        assert_eq!(&wav[0..4], b"RIFF");
        let (samples, rate) = crate::wav::decode_wav(&wav).expect("decode wav");
        assert!(rate >= 8000, "{rate}");
        assert!(samples.len() > 100, "{}", samples.len());
        // Automated tests never play the audio.
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn synthesizes_english_sapi_voice_when_winrt_has_none() {
        let voices = list_voices().expect("listing");
        let Some(voice) = voices.iter().find(|v| v.language == "en") else { return };
        let mut chosen = BTreeMap::new();
        chosen.insert("en".into(), voice.id.clone());
        let wav = WindowsSynthesizer::new(chosen).synthesize("Hello.", "en").await.expect("english synthesis");
        let (samples, _) = crate::wav::decode_wav(&wav).expect("decode wav");
        assert!(samples.len() > 100, "{}", samples.len());
    }
}
