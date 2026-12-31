//! Push-to-talk speech synthesis choices: cloud API, Windows system voices, and the downloadable
//! Supertonic model. Local engines never fall back to the cloud. The Windows card is built at
//! runtime and is never written to catalog.json.

use crate::state::AppState;
use kiku_components::{LocalizedText, MarketModel, MarketView, SUPERTONIC_3};
use kiku_config::UserSettings;
use kiku_voice::pipeline::Synthesize;
use kiku_voice::supertonic::{default_voices, RoutedSynthesizer, SupertonicEngine, SupertonicVoice, SUPERTONIC_LANGUAGES};
use kiku_voice::windows_tts::{
    installed_languages, list_voices, missing_voice_message, pick_voice, SystemVoice, WindowsSynthesizer, TTS_LANGUAGES,
};
use kiku_voice::VoiceError;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use tauri::State;

pub(crate) const WINDOWS_TTS_ID: &str = "windows-system-voices";

/// Official OpenRAIL-M text of Supertonic 3, copied unchanged from the model repo.
pub(crate) const SUPERTONIC_LICENSE: &str = include_str!("../../../../licenses/OpenRAIL-M-Supertonic-3.txt");

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WindowsTtsStatus {
    pub available: bool,
    pub reason: Option<String>,
    pub engine: String,
    pub voices: Vec<SystemVoice>,
    pub languages: Vec<String>,
    pub chosen: BTreeMap<String, String>,
    pub model_voices: BTreeMap<String, String>,
    pub missing: Vec<String>,
    pub engines: BTreeMap<String, String>,
    pub license_ack: bool,
    pub supertonic_installed: bool,
    pub supertonic_voices: Vec<SupertonicVoice>,
}

/// Adds the virtual Windows system-voice card. Not a downloadable catalog entry.
pub(crate) fn attach_windows_card(mut view: MarketView, settings: &UserSettings) -> MarketView {
    if let Some(card) = windows_card(settings) {
        view.models.push(card);
    }
    for model in &mut view.models {
        if model.id == SUPERTONIC_3 {
            model.in_use = settings.uses_tts_model();
        }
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

fn engine_map(settings: &UserSettings) -> BTreeMap<String, String> {
    TTS_LANGUAGES.iter().map(|l| (l.to_string(), settings.tts_engine_for(l).to_string())).collect()
}

pub(crate) fn windows_status(state: &AppState, settings: &UserSettings) -> WindowsTtsStatus {
    let engines = engine_map(settings);
    let license_ack = settings.tts_license_ack;
    let supertonic_installed = state.model_installed(SUPERTONIC_3);
    let supertonic_voices = default_voices();
    if !cfg!(windows) {
        return WindowsTtsStatus {
            available: false,
            reason: Some("not-windows".into()),
            engine: settings.tts_engine.clone(),
            voices: Vec::new(),
            languages: Vec::new(),
            chosen: settings.tts_voices.clone(),
            model_voices: settings.tts_model_voices.clone(),
            missing: TTS_LANGUAGES.iter().map(|s| s.to_string()).collect(),
            engines,
            license_ack,
            supertonic_installed,
            supertonic_voices,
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
            model_voices: settings.tts_model_voices.clone(),
        missing,
        engines,
        license_ack,
        supertonic_installed,
        supertonic_voices,
    }
}

fn apply_global_engine(settings: &mut UserSettings, engine: &str) {
    settings.tts_engine = engine.into();
    settings.tts_engines.clear();
    for language in TTS_LANGUAGES {
        settings.tts_engines.insert(language.into(), engine.into());
    }
    settings.normalize();
}

fn local_engine(state: &AppState, settings: &UserSettings) -> Result<SupertonicEngine, String> {
    if !state.model_installed(SUPERTONIC_3) {
        return Err("本地语音合成模型还没有下载。请在模型市场下载 Supertonic 3。".into());
    }
    let mut slot = state.local_tts.lock().unwrap_or_else(|p| p.into_inner());
    if slot.is_none() {
        let runtime = state.sherpa_runtime().map_err(|e| format!("语音合成运行库不可用：{e}"))?;
        let dir = state
            .coordinator
            .catalog()
            .install_dir(&kiku_components::ModelCatalog::find(SUPERTONIC_3).unwrap())
            .ok_or_else(|| "找不到模型目录。".to_string())?;
        *slot = Some(SupertonicEngine::start(runtime, dir).map_err(|e| e.to_string())?);
    }
    Ok(slot.as_ref().unwrap().clone().with_voices(settings.tts_model_voices.clone()))
}

/// Pipeline synthesizer for the current settings. Local engines never fall back to the cloud.
pub(crate) fn pipeline_synthesizer(state: &AppState, settings: &UserSettings) -> Result<Arc<dyn Synthesize>, String> {
    let mut by_language: BTreeMap<String, Arc<dyn Synthesize>> = BTreeMap::new();
    let mut fallback_error = BTreeMap::new();
    let mut windows: Option<Arc<dyn Synthesize>> = None;
    let mut local: Option<Arc<dyn Synthesize>> = None;
    let mut cloud: Option<Arc<dyn Synthesize>> = None;
    for language in TTS_LANGUAGES {
        let engine = settings.tts_engine_for(language);
        if engine.eq_ignore_ascii_case("Windows") {
            if !cfg!(windows) {
                fallback_error.insert(language.into(), "系统语音仅在 Windows 上可用。".into());
                continue;
            }
            if windows.is_none() {
                let status = windows_status(state, settings);
                if !status.available {
                    fallback_error.insert(language.into(), "这台电脑没有可用的系统语音。请在 Windows 语音设置中安装语音。".into());
                    continue;
                }
                windows = Some(Arc::new(WindowsSynthesizer::new(settings.tts_voices.clone())));
            }
            if let Some(synth) = windows.clone() {
                by_language.insert(language.into(), synth);
            }
        } else if engine.eq_ignore_ascii_case("TtsModel") {
            if !SUPERTONIC_LANGUAGES.contains(&language) {
                fallback_error.insert(language.into(), "Supertonic 3 不能读中文。请为中文改用 Windows 系统语音。".into());
                continue;
            }
            if local.is_none() {
                match local_engine(state, settings) {
                    Ok(engine) => local = Some(Arc::new(engine)),
                    // Only this language fails; the others keep their own engine.
                    Err(error) => {
                        fallback_error.insert(language.into(), error);
                        continue;
                    }
                }
            }
            if let Some(synth) = local.clone() {
                by_language.insert(language.into(), synth);
            }
        } else if state.cloud_feature_status(settings, kiku_config::api::Feature::Tts).ready() {
            if cloud.is_none() {
                cloud = Some(Arc::new(kiku_ai::TtsClient::new(state.tts.clone(), state.feature_keys(kiku_config::api::Feature::Tts))));
            }
            if let Some(synth) = cloud.clone() {
                by_language.insert(language.into(), synth);
            }
        } else {
            fallback_error.insert(language.into(), "按键同传需要可用的语音合成 API（设置 → API 设置）。".into());
        }
    }
    if by_language.is_empty() {
        return Err(fallback_error.values().next().cloned().unwrap_or_else(|| "没有可用的语音合成。".into()));
    }
    Ok(Arc::new(RoutedSynthesizer { by_language, fallback_error }))
}

pub(crate) fn pipeline_tts_ready(state: &AppState, settings: &UserSettings) -> bool {
    TTS_LANGUAGES.iter().any(|language| {
        let engine = settings.tts_engine_for(language);
        if engine.eq_ignore_ascii_case("Windows") {
            cfg!(windows) && windows_status(state, settings).available
        } else if engine.eq_ignore_ascii_case("TtsModel") {
            SUPERTONIC_LANGUAGES.contains(language) && state.model_installed(SUPERTONIC_3) && state.runtime_present()
        } else {
            // Cloud readiness only. `feature_status` treats any local language as local TTS
            // and would call back into this function.
            state.cloud_feature_status(settings, kiku_config::api::Feature::Tts).ready()
        }
    })
}

#[tauri::command]
pub(crate) fn windows_tts_status(state: State<AppState>) -> WindowsTtsStatus {
    windows_status(&state, &state.settings())
}

#[tauri::command]
pub(crate) fn select_tts_engine(state: State<AppState>, engine: String) -> Result<WindowsTtsStatus, String> {
    let mut settings = state.settings();
    if engine.eq_ignore_ascii_case("Windows") {
        if !cfg!(windows) {
            return Err("系统语音仅在 Windows 上可用。".into());
        }
        if !windows_status(&state, &settings).available {
            return Err("这台电脑没有可用的系统语音。请在 Windows 语音设置中安装语音。".into());
        }
        apply_global_engine(&mut settings, "Windows");
    } else if engine.eq_ignore_ascii_case("TtsModel") {
        if !state.model_installed(SUPERTONIC_3) {
            return Err("请先下载 Supertonic 3。".into());
        }
        settings.tts_engines.insert("ja".into(), "TtsModel".into());
        settings.tts_engines.insert("en".into(), "TtsModel".into());
        let zh = settings.tts_engine_for("zh");
        let zh = if zh.eq_ignore_ascii_case("TtsModel") {
            if windows_status(&state, &settings).available { "Windows" } else { "Api" }
        } else {
            zh
        };
        settings.tts_engines.insert("zh".into(), zh.into());
        settings.normalize();
    } else {
        apply_global_engine(&mut settings, "Api");
    }
    state.store_settings(settings.clone())?;
    Ok(windows_status(&state, &settings))
}

#[tauri::command]
pub(crate) fn select_tts_for_language(state: State<AppState>, language: String, engine: String) -> Result<WindowsTtsStatus, String> {
    let mut settings = state.settings();
    let language = kiku_core::language_tag(&language);
    if !TTS_LANGUAGES.contains(&language.as_str()) {
        return Err("按键同传目前只支持中文、日语和英语。".into());
    }
    let engine = if engine.eq_ignore_ascii_case("Windows") {
        "Windows"
    } else if engine.eq_ignore_ascii_case("TtsModel") {
        "TtsModel"
    } else {
        "Api"
    };
    if engine == "TtsModel" && !SUPERTONIC_LANGUAGES.contains(&language.as_str()) {
        return Err("Supertonic 3 不能读中文。请为中文改用 Windows 系统语音。".into());
    }
    if engine == "TtsModel" && !state.model_installed(SUPERTONIC_3) {
        return Err("请先下载 Supertonic 3。".into());
    }
    if engine == "Windows" {
        if !cfg!(windows) {
            return Err("系统语音仅在 Windows 上可用。".into());
        }
        if !windows_status(&state, &settings).available {
            return Err("这台电脑没有可用的系统语音。请在 Windows 语音设置中安装语音。".into());
        }
    }
    if settings.tts_engines.is_empty() {
        for code in TTS_LANGUAGES {
            settings.tts_engines.insert(code.into(), settings.tts_engine.clone());
        }
    }
    settings.tts_engines.insert(language, engine.into());
    settings.normalize();
    state.store_settings(settings.clone())?;
    Ok(windows_status(&state, &settings))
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
    Ok(windows_status(&state, &settings))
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

#[tauri::command]
pub(crate) fn set_tts_model_voice(state: State<AppState>, language: String, voice_id: String) -> Result<WindowsTtsStatus, String> {
    let language = kiku_core::language_tag(&language);
    if !SUPERTONIC_LANGUAGES.contains(&language.as_str()) || !default_voices().iter().any(|v| v.id == voice_id) {
        return Err("没有这个音色。".into());
    }
    let mut settings = state.settings();
    settings.tts_model_voices.insert(language, voice_id);
    state.store_settings(settings.clone())?;
    Ok(windows_status(&state, &settings))
}

#[tauri::command]
pub(crate) async fn supertonic_listen(state: State<'_, AppState>, language: String, voice_id: Option<String>) -> Result<(), String> {
    let mut settings = state.settings();
    let lang = kiku_core::language_tag(&language);
    if !SUPERTONIC_LANGUAGES.contains(&lang.as_str()) {
        return Err("Supertonic 3 不能读中文。请为中文改用 Windows 系统语音。".into());
    }
    if let Some(id) = voice_id.filter(|s| !s.trim().is_empty()) {
        settings.tts_model_voices.insert(lang.clone(), id);
    }
    let synth = local_engine(&state, &settings)?;
    let wav = synth.synthesize(preview_phrase(&lang), &lang).await.map_err(|e: VoiceError| e.to_string())?;
    play_wav(&settings, &wav).await
}

#[tauri::command]
pub(crate) fn ack_tts_license(state: State<AppState>) -> Result<WindowsTtsStatus, String> {
    let mut settings = state.settings();
    settings.tts_license_ack = true;
    state.store_settings(settings.clone())?;
    Ok(windows_status(&state, &settings))
}

#[tauri::command]
pub(crate) fn tts_license_text() -> String {
    SUPERTONIC_LICENSE.to_string()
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
        s.tts_engines.clear();
        s.normalize();
        assert_eq!(s.tts_engine, "Api");
        assert!(!s.uses_local_tts());
    }

    #[test]
    fn license_text_is_the_official_openrail_m() {
        assert!(SUPERTONIC_LICENSE.starts_with("BigScience Open RAIL-M License"));
        assert!(SUPERTONIC_LICENSE.contains("Attachment A"));
        assert_eq!(SUPERTONIC_LICENSE.replace("\r\n", "\n").len(), 15007, "unchanged, whatever the checkout does to line ends");
    }

    #[test]
    fn mixed_local_and_cloud_tts_does_not_ask_feature_status_for_the_api_language() {
        let mut s = UserSettings::default();
        s.tts_engines.insert("ja".into(), "TtsModel".into());
        s.tts_engines.insert("en".into(), "TtsModel".into());
        s.tts_engines.insert("zh".into(), "Api".into());
        s.normalize();
        assert!(s.uses_local_tts());
        assert_eq!(s.tts_engine_for("zh"), "Api");
        assert_eq!(s.tts_engine_for("ja"), "TtsModel");
    }
}
