//! Push-to-talk speech synthesis choices: cloud API, Windows system voices, and later a local model.
//! The Windows card is built at runtime and is never written to catalog.json.

use crate::state::AppState;
use kiku_components::{LocalizedText, MarketModel, MarketView};
use kiku_config::UserSettings;
use kiku_voice::pipeline::Synthesize;
use kiku_voice::windows_tts::{
    installed_languages, list_voices, missing_voice_message, pick_voice, SystemVoice, WindowsSynthesizer, TTS_LANGUAGES,
};
use kiku_voice::VoiceError;
use serde::Serialize;
use std::sync::Arc;
use tauri::State;

pub(crate) const WINDOWS_TTS_ID: &str = "windows-system-voices";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WindowsTtsStatus {
    pub available: bool,
    pub reason: Option<String>,
    pub engine: String,
    pub voices: Vec<SystemVoice>,
    pub languages: Vec<String>,
    pub chosen: std::collections::BTreeMap<String, String>,
    pub missing: Vec<String>,
}

/// Adds the virtual Windows system-voice card. Not a downloadable catalog entry.
pub(crate) fn attach_windows_card(mut view: MarketView, settings: &UserSettings) -> MarketView {
    if let Some(card) = windows_card(settings) {
        view.models.push(card);
    }
    view
}

fn windows_card(settings: &UserSettings) -> Option<MarketModel> {
    if !cfg!(windows) {
        return None;
    }
    let voices = list_voices().unwrap_or_default();
    let languages: Vec<String> = installed_languages(&voices).into_iter().filter(|l| TTS_LANGUAGES.contains(&l.as_str())).collect();
    let installed = !voices.is_empty();
    Some(MarketModel {
        id: WINDOWS_TTS_ID.into(),
        family: "Windows".into(),
        kind: "tts".into(),
        engine: "windows".into(),
        languages,
        streaming: false,
        size_label: String::new(),
        speed: String::new(),
        recommend_for: String::new(),
        tags: vec!["system".into()],
        revision: String::new(),
        min_app_version: String::new(),
        name: LocalizedText::new("Windows 系统语音", "Windows system voices", "Windows システム音声"),
        help: LocalizedText::new(
            "使用这台电脑已安装的系统语音，不需要下载，也不需要 API Key。",
            "Uses the voices already installed on this PC. No download and no API key.",
            "この PC に入っているシステム音声を使います。ダウンロードも API キーも不要です。",
        ),
        name_key: "Market.WindowsTts".into(),
        help_key: "Market.Help.WindowsTts".into(),
        builtin: true,
        installed,
        size_bytes: 0,
        total_bytes: 0,
        update_available: false,
        needs_newer_app: false,
        newer_needs_app: false,
        in_use: settings.uses_windows_tts(),
        supports_hotwords: false,
    })
}

pub(crate) fn windows_status(settings: &UserSettings) -> WindowsTtsStatus {
    if !cfg!(windows) {
        return WindowsTtsStatus {
            available: false,
            reason: Some("not-windows".into()),
            engine: settings.tts_engine.clone(),
            voices: Vec::new(),
            languages: Vec::new(),
            chosen: settings.tts_voices.clone(),
            missing: TTS_LANGUAGES.iter().map(|s| s.to_string()).collect(),
        };
    }
    let voices = list_voices().unwrap_or_default();
    let languages: Vec<String> = installed_languages(&voices).into_iter().filter(|l| TTS_LANGUAGES.contains(&l.as_str())).collect();
    let missing: Vec<String> = TTS_LANGUAGES.iter().filter(|l| !languages.iter().any(|x| x == *l)).map(|s| s.to_string()).collect();
    WindowsTtsStatus {
        available: !voices.is_empty(),
        reason: voices.is_empty().then(|| "no-voices".into()),
        engine: settings.tts_engine.clone(),
        voices,
        languages,
        chosen: settings.tts_voices.clone(),
        missing,
    }
}

/// Pipeline synthesizer for the current settings. Local engines never fall back to the cloud.
pub(crate) fn pipeline_synthesizer(state: &AppState, settings: &UserSettings) -> Result<Arc<dyn Synthesize>, String> {
    if settings.uses_windows_tts() {
        if !cfg!(windows) {
            return Err("系统语音仅在 Windows 上可用。".into());
        }
        let status = windows_status(settings);
        if !status.available {
            return Err("这台电脑没有可用的系统语音。请在 Windows 语音设置中安装语音。".into());
        }
        return Ok(Arc::new(WindowsSynthesizer::new(settings.tts_voices.clone())));
    }
    if settings.uses_tts_model() {
        return Err("本地语音合成模型还不能用。请改用 Windows 系统语音或云端语音合成。".into());
    }
    if !state.feature_status(settings, kiku_config::api::Feature::Tts).ready() {
        return Err("按键同传需要可用的语音合成 API（设置 → API 设置）。".into());
    }
    Ok(Arc::new(kiku_ai::TtsClient::new(state.tts.clone(), state.feature_keys(kiku_config::api::Feature::Tts))))
}

pub(crate) fn pipeline_tts_ready(state: &AppState, settings: &UserSettings) -> bool {
    if settings.uses_windows_tts() {
        cfg!(windows) && windows_status(settings).available
    } else if settings.uses_tts_model() {
        false
    } else {
        state.feature_status(settings, kiku_config::api::Feature::Tts).ready()
    }
}

#[tauri::command]
pub(crate) fn windows_tts_status(state: State<AppState>) -> WindowsTtsStatus {
    windows_status(&state.settings())
}

#[tauri::command]
pub(crate) fn select_tts_engine(state: State<AppState>, engine: String) -> Result<WindowsTtsStatus, String> {
    let mut settings = state.settings();
    settings.tts_engine = engine;
    settings.normalize();
    if settings.uses_windows_tts() {
        if !cfg!(windows) {
            return Err("系统语音仅在 Windows 上可用。".into());
        }
        if !windows_status(&settings).available {
            return Err("这台电脑没有可用的系统语音。请在 Windows 语音设置中安装语音。".into());
        }
    }
    if settings.uses_tts_model() {
        return Err("本地语音合成模型还不能用。".into());
    }
    state.store_settings(settings.clone())?;
    Ok(windows_status(&settings))
}

#[tauri::command]
pub(crate) fn set_tts_voice(state: State<AppState>, language: String, voice_id: String) -> Result<WindowsTtsStatus, String> {
    let mut settings = state.settings();
    let language = kiku_core::language_tag(&language);
    if !TTS_LANGUAGES.contains(&language.as_str()) {
        return Err("按键同传目前只支持中文、日语和英语。".into());
    }
    let voices = list_voices().map_err(|e| e.to_string())?;
    if pick_voice(&voices, &language, Some(&voice_id)).is_none_or(|v| v.id != voice_id) {
        return Err(missing_voice_message(&language));
    }
    settings.tts_voices.insert(language, voice_id);
    settings.normalize();
    state.store_settings(settings.clone())?;
    Ok(windows_status(&settings))
}

/// Synthesizes one sentence with the current engine and returns WAV bytes. Does not play.
pub(crate) async fn synthesize_preview(state: &AppState, language: &str, text: &str) -> Result<Vec<u8>, String> {
    let settings = state.settings();
    let synth = pipeline_synthesizer(state, &settings)?;
    synth.synthesize(text, language).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn windows_tts_listen(state: State<'_, AppState>, language: String, voice_id: Option<String>) -> Result<(), String> {
    let mut settings = state.settings();
    if let Some(id) = voice_id.filter(|s| !s.trim().is_empty()) {
        settings.tts_voices.insert(kiku_core::language_tag(&language), id);
    }
    // Preview uses Windows voices even before the card is selected, so the user can hear a voice.
    let synth = WindowsSynthesizer::new(settings.tts_voices.clone());
    let lang = kiku_core::language_tag(&language);
    let text = preview_phrase(&lang);
    let wav = synth.synthesize(text, &lang).await.map_err(|e: VoiceError| e.to_string())?;
    play_wav(&settings, &wav).await
}

pub(crate) async fn play_wav(settings: &UserSettings, wav: &[u8]) -> Result<(), String> {
    let (samples, rate) = kiku_voice::wav::decode_wav(wav).map_err(|e| e.to_string())?;
    let samples = kiku_voice::wav::resample_linear(&samples, rate, kiku_voice::OUTPUT_RATE);
    let target = match settings.voice_monitor_device_id.trim() {
        "" => kiku_voice::RenderTarget::Default,
        id => kiku_voice::RenderTarget::Device(id.to_string()),
    };
    let volume = if settings.voice_monitor_volume.is_finite() { settings.voice_monitor_volume.clamp(0.0, 1.0) } else { 0.6 };
    tokio::task::spawn_blocking(move || kiku_voice::play_once(target, samples, volume))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

pub(crate) fn preview_phrase(language: &str) -> &'static str {
    match kiku_core::language_tag(language).as_str() {
        "zh" => "这是按键同传的试听。",
        "ja" => "これは押して話す通訳の試聴です。",
        _ => "This is a push-to-talk interpretation test.",
    }
}

#[tauri::command]
pub(crate) fn open_windows_speech_settings() -> Result<(), String> {
    open_speech_settings()
}

#[cfg(windows)]
fn open_speech_settings() -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }
    let operation = wide(std::ffi::OsStr::new("open"));
    let file = wide(std::ffi::OsStr::new("ms-settings:speech"));
    let rc = unsafe {
        ShellExecuteW(std::ptr::null_mut(), operation.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
    };
    if (rc as isize) > 32 { Ok(()) } else { Err("无法打开 Windows 语音设置。".into()) }
}

#[cfg(not(windows))]
fn open_speech_settings() -> Result<(), String> {
    Err("系统语音仅在 Windows 上可用。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_card_is_virtual_and_not_a_download() {
        let settings = UserSettings::default();
        let card = windows_card(&settings);
        if cfg!(windows) {
            let card = card.expect("Windows shows the system voice card");
            assert_eq!(card.id, WINDOWS_TTS_ID);
            assert_eq!(card.kind, "tts");
            assert!(card.builtin);
            assert_eq!(card.total_bytes, 0);
            assert!(card.size_label.is_empty());
        } else {
            assert!(card.is_none());
        }
    }

    #[test]
    fn local_tts_never_selects_the_cloud_client_path() {
        let mut s = UserSettings { tts_engine: "Windows".into(), ..UserSettings::default() };
        s.normalize();
        assert!(s.uses_windows_tts());
        assert!(s.uses_local_tts());
        s.tts_engine = "TtsModel".into();
        s.normalize();
        assert!(s.uses_tts_model());
        s.tts_engine = "cloud-please".into();
        s.normalize();
        assert_eq!(s.tts_engine, "Api");
        assert!(!s.uses_local_tts());
    }
}
