//! Tauri commands. They call the crates; they do not reimplement recognition, download or storage.

use crate::host::{self, StartOptions};
use crate::state::AppState;
use crate::views::{MeetingView, SegmentView, timeline_segments};
use kiku_audio::devices::{capture_devices, default_output};
use kiku_components::{ComponentKind, CpuFacts, EnvironmentFacts, InstallProgress, ModelCatalog, ModelCatalogEntry, check_environment};
use kiku_config::{DictionaryProfile, UserSettings};
use kiku_core::diagnostics::overall_status;
use kiku_core::parse_id;
use kiku_recording::windows::enumerate_windows;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type Res<T> = Result<T, String>;

fn id(value: &str) -> Res<Uuid> {
    parse_id(value).ok_or_else(|| format!("无效的会议 ID：{value}"))
}

// ---- startup / settings -------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bootstrap {
    version: &'static str,
    settings: UserSettings,
    session: String,
    live: Option<MeetingView>,
    key_set: bool,
    output_root: String,
    recovery: String,
}

/// Everything the main window needs on load, in one round trip.
#[tauri::command]
pub(crate) fn bootstrap(state: State<AppState>) -> Bootstrap {
    let live = host::live_session_id(&state)
        .and_then(|id| state.store.get_session(id).ok().flatten())
        .map(|s| MeetingView::from_stored(&s, true));
    Bootstrap {
        version: env!("CARGO_PKG_VERSION"),
        settings: state.settings(),
        session: state.machine.state().as_str().into(),
        live,
        key_set: state
            .feature_status(&state.settings(), kiku_config::api::Feature::Translation)
            .ready(),
        output_root: state
            .storage_options
            .resolve_output_root()
            .display()
            .to_string(),
        recovery: state
            .recovery
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone(),
    }
}

#[tauri::command]
pub(crate) fn get_settings(state: State<AppState>) -> UserSettings {
    state.settings()
}

/// Saves the general settings pages. The API settings (providers, feature choices) are owned by
/// the API page's own commands, so a page holding an older copy cannot overwrite them.
#[tauri::command]
pub(crate) fn save_settings(state: State<AppState>, settings: UserSettings) -> Res<()> {
    state.store_settings(keep_api_settings(settings, &state.settings()))
}

/// A general save never changes the API profiles, the push-to-talk installed/enabled flags or the
/// local model choices: those have their own commands (API settings; `voice_set_installed` /
/// `voice_enable` / `voice_disable`; `select_local_model`), so a page holding an older copy
/// cannot undo them.
fn keep_api_settings(mut incoming: UserSettings, current: &UserSettings) -> UserSettings {
    incoming.local_models = current.local_models.clone();
    incoming.translation_local_model = current.translation_local_model.clone();
    incoming.voice_installed = current.voice_installed;
    incoming.voice_enabled = current.voice_enabled;
    incoming.api_providers = current.api_providers.clone();
    incoming.primary_provider_id = current.primary_provider_id.clone();
    incoming.api_features = current.api_features.clone();
    incoming.api_settings_version = current.api_settings_version;
    incoming.tts_engine = current.tts_engine.clone();
    incoming.tts_voices = current.tts_voices.clone();
    incoming.tts_model_voices = current.tts_model_voices.clone();
    incoming.tts_engines = current.tts_engines.clone();
    incoming.tts_license_ack = current.tts_license_ack;
    incoming
}

// ---- dictionaries ------------------------------------------------------------------------------

#[tauri::command]
pub(crate) fn list_dictionaries(
    state: State<AppState>,
    language: String,
) -> Vec<DictionaryProfile> {
    state.dictionaries.profiles(Some(&language))
}

#[tauri::command]
pub(crate) fn active_dictionary(state: State<AppState>, language: String) -> DictionaryProfile {
    state.dictionaries.active_profile(&language)
}

#[tauri::command]
pub(crate) fn save_dictionary(
    state: State<AppState>,
    profile: DictionaryProfile,
) -> Res<DictionaryProfile> {
    state.dictionaries.upsert(&profile)
}

#[tauri::command]
pub(crate) fn activate_dictionary(state: State<AppState>, language: String, id: Uuid) -> Res<()> {
    state.dictionaries.set_active(&language, id)
}

#[tauri::command]
pub(crate) fn delete_dictionary(state: State<AppState>, id: Uuid) -> Res<()> {
    state.dictionaries.delete(id)
}

#[tauri::command]
pub(crate) fn restore_dictionaries(state: State<AppState>) -> Res<()> {
    state
        .dictionaries
        .restore_built_in_defaults()
        .map_err(|e| e.to_string())
}

// ---- environment and models ------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnvironmentView {
    checks: Vec<kiku_core::diagnostics::DependencyCheck>,
    overall: String,
}

/// Runs probes (FFmpeg `-version`, sherpa runtime and model files), so it runs off the UI thread.
#[tauri::command]
pub(crate) async fn environment(state: State<'_, AppState>) -> Res<EnvironmentView> {
    let settings = state.settings();
    let asr = state.feature_status(&settings, kiku_config::api::Feature::Asr);
    let translation = state.feature_status(&settings, kiku_config::api::Feature::Translation);
    let facts = EnvironmentFacts {
        base_dir: state.base.clone(),
        ffmpeg_configured: settings.ffmpeg_path.clone(),
        output_directory: state.storage_options.resolve_output_root(),
        database_path: state.storage_options.resolve_database_path(),
        minimum_free_gb: state.minimum_free_gb,
        sherpa_runtime_dir: state.runtime_dir(),
        model_directory: Some(state.model_directory.clone()),
        caption_mode: settings.caption_mode,
        local_asr_model: state.probed_local_model_id(&settings),
        speaker_labels: settings.speaker_labels,
        speech_required: settings.enable_speech_recognition,
        has_output_device: default_output().is_some(),
        translation_enabled: settings.translation_enabled,
        translation_configured: translation.ready(),
        asr_api_ready: asr.ready(),
    };
    tokio::task::spawn_blocking(move || {
        let mut checks = check_environment(&facts, true);
        crate::market::soften_missing_model(&mut checks);
        let overall = format!("{:?}", overall_status(&checks));
        EnvironmentView { checks, overall }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn model_status(state: State<AppState>) -> Vec<kiku_components::ModelInstallStatus> {
    state.coordinator.statuses()
}

/// The local model choice per language for the environment page.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalModelChoices {
    /// The model the user chose per local language (the default one when never chosen).
    chosen: BTreeMap<String, String>,
    /// The model live captions run now, for each available language (the chosen one, or another
    /// installed one).
    active: BTreeMap<String, String>,
    /// This computer is strong enough to recommend the streaming models (never applied by itself).
    recommend_streaming: bool,
    cpu: CpuFacts,
    /// Every supported caption language, in display order.
    languages: Vec<LanguageModels>,
}

/// The local models of one caption language.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LanguageModels {
    code: &'static str,
    /// Every catalog model serving the language, preferred first.
    model_ids: Vec<String>,
    installed_ids: Vec<String>,
    /// `None`: the language is not available.
    active_id: Option<String>,
}

/// CPU facts do not change while the app runs.
fn cpu_facts() -> CpuFacts {
    static FACTS: std::sync::OnceLock<CpuFacts> = std::sync::OnceLock::new();
    *FACTS.get_or_init(CpuFacts::detect)
}

#[tauri::command]
pub(crate) fn local_model_choices(state: State<AppState>) -> LocalModelChoices {
    local_choices(&state.settings(), state.coordinator.catalog(), cpu_facts())
}

/// Answers whether a model is installed, looking at the disk once per model.
fn installed_once(catalog: &ModelCatalog) -> impl Fn(&ModelCatalogEntry) -> bool + '_ {
    let seen = std::cell::RefCell::new(BTreeMap::new());
    move |e| *seen.borrow_mut().entry(e.component_id.clone()).or_insert_with(|| catalog.is_installed(e))
}

fn local_choices(settings: &UserSettings, catalog: &ModelCatalog, cpu: CpuFacts) -> LocalModelChoices {
    let installed = installed_once(catalog);
    let mut chosen = BTreeMap::new();
    let mut active = BTreeMap::new();
    let mut languages = Vec::new();
    for code in kiku_core::LOCAL_LANGUAGES {
        let choice = settings.local_model_choice(code);
        if let Some(model) = ModelCatalog::chosen_local_model(code, choice) {
            chosen.insert(code.to_string(), model.component_id);
        }
        let active_id = ModelCatalog::resolve_local_model(code, choice, &installed).map(|e| e.component_id);
        if let Some(id) = &active_id {
            active.insert(code.to_string(), id.clone());
        }
        let models = ModelCatalog::local_models_for(code);
        languages.push(LanguageModels {
            code,
            installed_ids: models.iter().filter(|e| installed(e)).map(|e| e.component_id.clone()).collect(),
            model_ids: models.into_iter().map(|e| e.component_id).collect(),
            active_id,
        });
    }
    LocalModelChoices { chosen, active, recommend_streaming: cpu.recommends_streaming(), cpu, languages }
}

/// Makes the installed model `component_id` the local model of `languages`, or of every language
/// it serves. The choice applies to the next meeting.
#[tauri::command]
pub(crate) fn select_local_model(state: State<AppState>, component_id: String, languages: Option<Vec<String>>) -> Res<LocalModelChoices> {
    let mut settings = state.settings();
    choose_local_model(&mut settings, state.coordinator.catalog(), &component_id, languages.as_deref())?;
    tracing::info!(model = %component_id, "local model chosen");
    state.store_settings(settings)?;
    Ok(local_model_choices(state))
}

/// Makes the installed translation model `component_id` the on-device translation engine and
/// switches the translation engine to local. The other engine is unloaded; the choice applies
/// to the next caption. Nothing switches by itself: the user picks the model here.
#[tauri::command]
pub(crate) fn select_translation_model(state: State<AppState>, component_id: String) -> Res<()> {
    let entry = ModelCatalog::find(&component_id)
        .filter(|e| e.kind == ComponentKind::TranslationModel)
        .ok_or_else(|| format!("未知的本地翻译模型：{component_id}"))?;
    if !state.coordinator.catalog().is_installed(&entry) {
        return Err("请先下载这个模型，再选用。".into());
    }
    let mut settings = state.settings();
    let previous = settings.local_translation_model().to_string();
    let changed = !previous.eq_ignore_ascii_case(&entry.component_id) || !settings.uses_local_translation();
    if changed {
        settings.translation_local_model = entry.component_id.clone();
        settings.translation_engine = "Local".into();
        state.store_settings(settings)?;
        if !previous.eq_ignore_ascii_case(&entry.component_id) {
            state.local_mt.unload_model(&previous);
        }
        tracing::info!(model = %entry.component_id, "local translation model chosen");
    }
    Ok(())
}

fn choose_local_model(settings: &mut UserSettings, catalog: &ModelCatalog, component_id: &str, languages: Option<&[String]>) -> Res<()> {
    let entry = ModelCatalog::find(component_id)
        .filter(|e| e.kind == ComponentKind::LocalAsrModel)
        .ok_or_else(|| format!("未知的本地识别模型：{component_id}"))?;
    if !catalog.is_installed(&entry) {
        return Err("请先下载这个模型，再选用。".into());
    }
    let served = ModelCatalog::languages_of(&entry);
    let wanted = match languages {
        None => served,
        Some(list) => list
            .iter()
            .map(|l| kiku_core::local_language(l).filter(|c| served.contains(c)).ok_or_else(|| format!("这个模型不支持 {l}。")))
            .collect::<Res<Vec<_>>>()?,
    };
    if wanted.is_empty() {
        return Err("请至少选择一种语言。".into());
    }
    for language in wanted {
        settings.local_models.insert(language.to_string(), entry.component_id.clone());
    }
    Ok(())
}

/// The model each language of `entry` runs before `entry` is installed.
fn working_models(settings: &UserSettings, catalog: &ModelCatalog, entry: &ModelCatalogEntry) -> Vec<(&'static str, Option<String>)> {
    let installed = installed_once(catalog);
    ModelCatalog::languages_of(entry)
        .into_iter()
        .map(|l| (l, ModelCatalog::resolve_local_model(l, settings.local_model_choice(l), &installed).map(|e| e.component_id)))
        .collect()
}

/// After `entry` was installed: languages that had no working model take it, and the others keep
/// the model they had. A model running without a stored choice (older settings) counts as a
/// working choice and is written down, so the new model cannot displace it. True when the
/// settings changed.
fn choose_after_install(settings: &mut UserSettings, catalog: &ModelCatalog, entry: &ModelCatalogEntry, before: &[(&'static str, Option<String>)]) -> bool {
    let installed = installed_once(catalog);
    if !installed(entry) {
        return false;
    }
    let mut changed = false;
    for (language, working) in before {
        let stored = ModelCatalog::selected_local_model(language, settings.local_model_choice(language)).filter(|e| installed(e));
        if stored.is_some() {
            continue;
        }
        let kept = working.as_deref().and_then(|id| ModelCatalog::selected_local_model(language, Some(id))).filter(|e| installed(e));
        let id = kept.map_or_else(|| entry.component_id.clone(), |e| e.component_id);
        settings.local_models.insert(language.to_string(), id);
        changed = true;
    }
    changed
}

#[tauri::command]
pub(crate) async fn download_model(
    app: AppHandle,
    state: State<'_, AppState>,
    which: String,
) -> Res<()> {
    if which.trim().eq_ignore_ascii_case(kiku_components::SUPERTONIC_3) && !state.settings().tts_license_ack {
        return Err("下载前请先阅读并确认 Supertonic 的使用条款。".into());
    }
    let cancel = CancellationToken::new();
    *state
        .download_cancel
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = cancel.clone();
    let app2 = app.clone();
    let which2 = which.clone();
    let progress = move |p: InstallProgress| {
        let _ = app2.emit(
            "model-progress",
            serde_json::json!({ "which": which2, "progress": p }),
        );
    };
    let entry = ModelCatalog::find(&which);
    let before = entry.as_ref().map(|e| working_models(&state.settings(), state.coordinator.catalog(), e)).unwrap_or_default();
    state
        .coordinator
        .install_by_id(&which, &progress, &cancel)
        .await
        .map_err(|e| format!("{}: {e}", e.code()))?;
    if let Some(entry) = entry.filter(|e| e.kind == ComponentKind::LocalAsrModel) {
        let mut settings = state.settings();
        if choose_after_install(&mut settings, state.coordinator.catalog(), &entry, &before) {
            // The model is installed either way; without the stored choice it still runs.
            if let Err(e) = state.store_settings(settings) {
                tracing::warn!(error = %e, "the installed model was not chosen");
            }
        }
        state.schedule_prewarm();
    }
    Ok(())
}

/// Deletes a downloaded model from the model market. Refused for the VAD (every caption mode
/// needs it), for the local translation model while it is the translation engine, while a
/// meeting runs and while a session uses the model. The settings stay as they are: languages of
/// a removed caption model fall back to another installed one or become unavailable.
#[tauri::command]
pub(crate) fn uninstall_model(state: State<AppState>, component_id: String) -> Res<()> {
    let id = component_id.trim();
    let entry = ModelCatalog::find(id).ok_or_else(|| format!("未知的模型：{id}"))?;
    let settings = state.settings();
    let meeting = state.machine.is_busy() || host::live_session_id(&state).is_some();
    uninstall_allowed(&settings, &entry, meeting, state.model_in_use(&entry.component_id))?;
    if entry.kind == ComponentKind::TranslationModel {
        state.local_mt.unload_model(&entry.component_id);
    }
    if entry.kind == ComponentKind::TtsModel {
        if let Some(engine) = state.local_tts.lock().unwrap_or_else(|p| p.into_inner()).take() {
            engine.unload();
        }
    }
    let removed = state.coordinator.uninstall(&entry).map_err(|e| format!("{}: {e}", e.code()));
    state.models_changed();
    removed?;
    tracing::info!(model = %id, "model uninstalled");
    Ok(())
}

fn uninstall_allowed(settings: &UserSettings, entry: &ModelCatalogEntry, meeting_live: bool, in_use: bool) -> Res<()> {
    if meeting_live {
        return Err("会议进行中，结束后再卸载模型。".into());
    }
    match entry.kind {
        ComponentKind::VadModel => Err("语音切分模型（VAD）是必需组件，不能卸载。".into()),
        ComponentKind::TranslationModel
            if settings.uses_local_translation() && settings.local_translation_model().eq_ignore_ascii_case(&entry.component_id) =>
        {
            Err("翻译引擎正在使用这个本地模型，请先改用其他翻译引擎或模型再卸载。".into())
        }
        ComponentKind::TtsModel if settings.uses_tts_model() => {
            Err("语音合成正在使用这个本地模型，请先改用其他语音再卸载。".into())
        }
        _ if in_use => Err("这个模型正在使用中，识别结束后再卸载。".into()),
        _ => Ok(()),
    }
}

#[tauri::command]
pub(crate) fn cancel_download(state: State<AppState>) {
    state
        .download_cancel
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .cancel();
}

// ---- audio and capture targets -----------------------------------------------------------------

/// Thumbnails of each monitor and capturable window. Blocking (GDI), so it stays off the UI thread.
#[tauri::command]
pub(crate) async fn capture_previews() -> Res<Vec<kiku_recording::preview::CapturePreview>> {
    tokio::task::spawn_blocking(kiku_recording::preview::capture_previews)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn audio_devices() -> serde_json::Value {
    serde_json::json!({
        "output": default_output(),
        "inputs": capture_devices(),
        "windows": enumerate_windows(),
    })
}

#[tauri::command]
pub(crate) fn meter_start(state: State<AppState>, device_id: Option<String>) -> bool {
    state.meter.start(device_id)
}

#[tauri::command]
pub(crate) fn meter_level(state: State<AppState>) -> f64 {
    state.meter.level()
}

#[tauri::command]
pub(crate) fn meter_stop(state: State<AppState>) {
    state.meter.stop();
}

// ---- meetings ----------------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn meeting_start(
    app: AppHandle,
    state: State<'_, AppState>,
    options: Option<StartOptions>,
) -> Res<kiku_core::session::PreflightReport> {
    host::start(&state, &app, options).await
}

#[tauri::command]
pub(crate) async fn meeting_stop(app: AppHandle, state: State<'_, AppState>) -> Res<()> {
    host::stop(&state, &app).await
}

#[tauri::command]
pub(crate) fn set_live_translation(state: State<AppState>, enabled: bool) -> Res<()> {
    host::set_live_translation(&state, enabled)
}

#[tauri::command]
pub(crate) fn recent_meetings(state: State<AppState>, limit: Option<i64>) -> Res<Vec<MeetingView>> {
    let live = host::live_session_id(&state);
    let sessions = state
        .store
        .get_recent_sessions(limit.unwrap_or(20).clamp(1, 200))
        .map_err(|e| e.to_string())?;
    Ok(sessions
        .iter()
        .map(|s| MeetingView::from_stored(s, Some(s.session.id) == live))
        .collect())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MeetingDetail {
    meeting: MeetingView,
    segments: Vec<SegmentView>,
}

#[tauri::command]
pub(crate) fn meeting_detail(state: State<AppState>, session_id: String) -> Res<MeetingDetail> {
    let session_id = id(&session_id)?;
    let stored = state
        .store
        .get_session(session_id)
        .map_err(|e| e.to_string())?
        .ok_or("会议不存在。")?;
    let segments = state
        .store
        .get_segments(session_id)
        .map_err(|e| e.to_string())?;
    let live = host::live_session_id(&state) == Some(session_id);
    Ok(MeetingDetail {
        meeting: MeetingView::from_stored(&stored, live),
        segments: timeline_segments(&segments),
    })
}

/// Deletes the database rows and moves the meeting folder out of the way (quarantine first, so a
/// crash mid-delete never leaves a half-deleted folder that looks valid).
#[tauri::command]
pub(crate) fn delete_meeting(
    app: AppHandle,
    state: State<AppState>,
    session_id: String,
) -> Res<()> {
    let session_id = id(&session_id)?;
    if host::live_session_id(&state) == Some(session_id) {
        return Err("会议进行中，不能删除。".into());
    }
    kiku_storage::delete_session(&state.store, &state.storage_options, session_id)
        .map_err(|e| e.to_string())?;
    let _ = app.emit("meeting-deleted", kiku_core::id_n(&session_id));
    Ok(())
}

/// Opens a meeting file or folder in Explorer. Only paths inside the output root are allowed.
#[tauri::command]
pub(crate) fn open_path(state: State<AppState>, path: String, select: Option<bool>) -> Res<()> {
    let target = PathBuf::from(&path);
    let root = state.storage_options.resolve_output_root();
    kiku_storage::ensure_within_root(&root, &target).map_err(|e| e.to_string())?;
    if !target.exists() {
        return Err("文件或文件夹不存在。".into());
    }
    let mut command = std::process::Command::new("explorer.exe");
    if select.unwrap_or(false) {
        command.arg(format!("/select,{}", target.display()));
    } else {
        command.arg(&target);
    }
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Display names for this meeting (`speakers.json`). Missing or invalid files are an empty map.
#[tauri::command]
pub(crate) fn get_speaker_names(
    state: State<AppState>,
    session_id: String,
) -> Res<std::collections::HashMap<String, String>> {
    let (_, dir) = meeting_dir(&state, &session_id)?;
    Ok(kiku_storage::load_speaker_names(&dir))
}

/// Replaces this meeting's display names and tells every window to reload them.
/// The payload of `speaker-names-changed` is the meeting id.
/// When this meeting is remembering voices, a new name enrolls that label's centroid.
#[tauri::command]
pub(crate) fn set_speaker_names(
    app: AppHandle,
    state: State<AppState>,
    session_id: String,
    names: std::collections::HashMap<String, String>,
) -> Res<std::collections::HashMap<String, String>> {
    let (sid, dir) = meeting_dir(&state, &session_id)?;
    let voices = state.voices.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let saved = if let Some(voices) = voices.as_ref().filter(|v| v.session_id == sid && v.active()) {
        voices.save_names_and_enroll(&names)?
    } else {
        kiku_storage::save_speaker_names(&dir, &names).map_err(|e| e.to_string())?;
        kiku_storage::load_speaker_names(&dir)
    };
    let _ = app.emit("speaker-names-changed", kiku_core::id_n(&sid));
    Ok(saved)
}

/// The line `segment_id` of meeting `session_id`, or an error when it belongs elsewhere.
fn meeting_line(state: &AppState, session_id: &str, segment_id: &str) -> Res<(uuid::Uuid, PathBuf, uuid::Uuid)> {
    let (sid, dir) = meeting_dir(state, session_id)?;
    let seg = id(segment_id)?;
    let line = state.store.get_segment(seg).map_err(|e| e.to_string())?.ok_or("这条字幕已不存在。")?;
    if line.session_id != sid {
        return Err("这条字幕不属于当前会议。".into());
    }
    Ok((sid, dir, seg))
}

/// Rewrites transcript.txt/srt/json after a hand edit. A live meeting's recorder does it itself.
fn reexport(state: &AppState, sid: uuid::Uuid, dir: &std::path::Path) {
    if host::live_session_id(state) == Some(sid) {
        return;
    }
    if let Err(e) = state.exporter.export(&state.store, sid, dir) {
        tracing::warn!(error = %e, "re-export after a caption edit failed");
    }
}

/// Moves one caption line to another speaker (`S1`, `S2`, …). Minutes already written keep the
/// old speaker until they are regenerated.
#[tauri::command]
pub(crate) fn set_segment_speaker(
    app: AppHandle,
    state: State<AppState>,
    session_id: String,
    segment_id: String,
    speaker: String,
) -> Res<()> {
    let label = speaker.trim();
    let valid = label.len() > 1 && label.starts_with('S') && label[1..].chars().all(|c| c.is_ascii_digit());
    if !valid {
        return Err("说话人标签无效。".into());
    }
    let (sid, dir, seg) = meeting_line(&state, &session_id, &segment_id)?;
    state.store.set_segment_speaker(seg, Some(label)).map_err(|e| e.to_string())?;
    tracing::info!(session = %kiku_core::id_n(&sid), speaker = label, "caption line reassigned");
    reexport(&state, sid, &dir);
    let _ = app.emit("segment-changed", SegmentChange { session_id: kiku_core::id_n(&sid), segment_id: kiku_core::id_n(&seg), speaker: Some(label.into()), deleted: false });
    Ok(())
}

/// Deletes one caption line (small talk, a misfire). The recording is not touched.
#[tauri::command]
pub(crate) fn delete_segment(
    app: AppHandle,
    state: State<AppState>,
    session_id: String,
    segment_id: String,
) -> Res<()> {
    let (sid, dir, seg) = meeting_line(&state, &session_id, &segment_id)?;
    state.store.delete_segment(seg).map_err(|e| e.to_string())?;
    tracing::info!(session = %kiku_core::id_n(&sid), "caption line deleted");
    reexport(&state, sid, &dir);
    let _ = app.emit("segment-changed", SegmentChange { session_id: kiku_core::id_n(&sid), segment_id: kiku_core::id_n(&seg), speaker: None, deleted: true });
    Ok(())
}

/// Sent to every window after a caption line is reassigned or deleted by hand.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SegmentChange {
    session_id: String,
    segment_id: String,
    speaker: Option<String>,
    deleted: bool,
}

fn remembered_voices(state: &AppState) -> Option<std::sync::Arc<crate::voice_memory::MeetingVoices>> {
    state.voices.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// People whose voice was remembered on this PC. Empty when the switch has never enrolled anyone.
#[tauri::command]
pub(crate) fn list_voiceprints(state: State<AppState>) -> Res<Vec<kiku_config::VoiceprintInfo>> {
    let voices = remembered_voices(&state);
    crate::voice_memory::list(voices.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn rename_voiceprint(
    app: AppHandle,
    state: State<AppState>,
    from: String,
    to: String,
) -> Res<Vec<kiku_config::VoiceprintInfo>> {
    let voices = remembered_voices(&state);
    crate::voice_memory::rename(voices.as_deref(), &app, &from, &to).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn delete_voiceprint(
    app: AppHandle,
    state: State<AppState>,
    name: String,
) -> Res<Vec<kiku_config::VoiceprintInfo>> {
    let voices = remembered_voices(&state);
    crate::voice_memory::delete(voices.as_deref(), &app, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn delete_all_voiceprints(app: AppHandle, state: State<AppState>) -> Res<()> {
    let voices = remembered_voices(&state);
    crate::voice_memory::delete_all(voices.as_deref(), &app).map_err(|e| e.to_string())
}

/// The id and folder of a stored meeting.
fn meeting_dir(state: &AppState, session_id: &str) -> Res<(uuid::Uuid, PathBuf)> {
    let sid = id(session_id)?;
    let stored = state
        .store
        .get_session(sid)
        .map_err(|e| e.to_string())?
        .ok_or("会议不存在。")?;
    Ok((sid, PathBuf::from(&stored.session.output_directory)))
}

// ---- overlay and playback windows (created on demand, closed when hidden) ---------------------
//
// These commands are async on purpose. `WebviewWindowBuilder::build` and `Window::close` hop to
// the UI thread and wait for it. A synchronous command already *is* that thread, so on Windows the
// wait deadlocks the whole app — the overlay button, the stop button and the tray all stop
// responding (Tauri window docs; wry#583). The tray spawns these instead of calling them inline.

pub(crate) const OVERLAY: &str = "overlay";
const PLAYBACK: &str = "playback";

#[tauri::command]
pub(crate) async fn show_overlay(app: AppHandle, state: State<'_, AppState>) -> Res<()> {
    open_overlay(&app, &state.settings()).await
}

pub(crate) async fn open_overlay(app: &AppHandle, settings: &kiku_config::UserSettings) -> Res<()> {
    let window = match app.get_webview_window(OVERLAY) {
        Some(window) => window,
        None => WebviewWindowBuilder::new(
            app,
            OVERLAY,
            WebviewUrl::App("index.html?view=overlay".into()),
        )
        .title("KikuCaption")
        .inner_size(920.0, 180.0)
        .min_inner_size(320.0, 80.0)
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .skip_taskbar(true)
        .always_on_top(settings.subtitle_topmost)
        .resizable(true)
        .build()
        .map_err(|e| e.to_string())?,
    };
    let _ = window.set_ignore_cursor_events(settings.click_through);
    let _ = window.set_always_on_top(settings.subtitle_topmost);
    window.show().map_err(|e| e.to_string())?;
    let _ = app.emit("overlay-visible", true);
    crate::tray::sync(app);
    Ok(())
}

/// Closing (not hiding) frees the overlay's WebView2 process.
#[tauri::command]
pub(crate) async fn hide_overlay(app: AppHandle) -> Res<()> {
    if let Some(window) = app.get_webview_window(OVERLAY) {
        window.close().map_err(|e| e.to_string())?;
    }
    let _ = app.emit("overlay-visible", false);
    crate::tray::sync(&app);
    Ok(())
}

#[tauri::command]
pub(crate) fn overlay_visible(app: AppHandle) -> bool {
    app.get_webview_window(OVERLAY)
        .is_some_and(|w| w.is_visible().unwrap_or(false))
}

#[tauri::command]
pub(crate) fn set_click_through(app: AppHandle, state: State<AppState>, enabled: bool) -> Res<()> {
    let mut settings = state.settings();
    settings.click_through = enabled;
    state.store_settings(settings)?;
    if let Some(window) = app.get_webview_window(OVERLAY) {
        window
            .set_ignore_cursor_events(enabled)
            .map_err(|e| e.to_string())?;
    }
    crate::tray::sync(&app);
    Ok(())
}

#[tauri::command]
pub(crate) async fn open_playback(
    app: AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    start_ms: Option<u64>,
) -> Res<()> {
    let sid = id(&session_id)?;
    let stored = state
        .store
        .get_session(sid)
        .map_err(|e| e.to_string())?
        .ok_or("会议不存在。")?;
    if !crate::recording::has_usable_recording(stored.session.recording_path.as_deref()) {
        return Err("这次会议没有录屏文件。".into());
    }
    let key = kiku_core::id_n(&sid);
    if let Some(window) = app.get_webview_window(PLAYBACK) {
        app.emit_to(
            PLAYBACK,
            "playback-open",
            serde_json::json!({ "sessionId": key, "startMs": start_ms }),
        )
            .map_err(|e| e.to_string())?;
        let _ = window.unminimize();
        window.show().map_err(|e| e.to_string())?;
        return window.set_focus().map_err(|e| e.to_string());
    }
    WebviewWindowBuilder::new(
        &app,
        PLAYBACK,
        WebviewUrl::App(
            match start_ms {
                Some(ms) => format!("index.html?view=playback&session={key}&t={ms}"),
                None => format!("index.html?view=playback&session={key}"),
            }
            .into(),
        ),
    )
    .title("KikuCaption")
    .inner_size(1100.0, 700.0)
    .min_inner_size(640.0, 420.0)
    .build()
    .map(|_| ())
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn wav_capture_start(state: State<'_, AppState>) -> Res<crate::audio_tools::WavStatus> {
    crate::audio_tools::start(&state)
}

#[tauri::command]
pub(crate) fn wav_capture_status(state: State<'_, AppState>) -> crate::audio_tools::WavStatus {
    crate::audio_tools::status(&state)
}

#[tauri::command]
pub(crate) fn wav_capture_stop(state: State<'_, AppState>) -> crate::audio_tools::WavStatus {
    crate::audio_tools::stop(&state)
}

#[tauri::command]
pub(crate) async fn recognize_wav(
    state: State<'_, AppState>,
    path: String,
    language: String,
    caption_mode: Option<String>,
) -> Res<Vec<crate::audio_tools::RecognizedLine>> {
    let mode = caption_mode.as_deref().map(kiku_core::CaptionMode::parse_or_default);
    crate::audio_tools::recognize(&state, &path, &language, mode).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_saves_keep_the_api_settings() {
        let mut current = UserSettings {
            primary_provider_id: "p1".into(),
            api_settings_version: 1,
            ..UserSettings::default()
        };
        current.api_features.translation.model = "m".into();
        current.voice_installed = true;
        current.voice_enabled = true;
        let stale = UserSettings {
            ui_language: "ja-JP".into(),
            voice_target_language: "ja".into(),
            ..UserSettings::default()
        };
        let merged = keep_api_settings(stale, &current);
        assert_eq!(merged.ui_language, "ja-JP");
        assert_eq!(
            (
                merged.primary_provider_id.as_str(),
                merged.api_settings_version
            ),
            ("p1", 1)
        );
        assert_eq!(merged.api_features.translation.model, "m");
        assert!(merged.voice_installed && merged.voice_enabled, "voice flags are owned by the voice commands");
        assert_eq!(merged.voice_target_language, "ja", "other voice settings come from the page");
        let mut chosen = current.clone();
        chosen.local_models.insert("ja".into(), kiku_components::NEMOTRON_JA.into());
        let merged = keep_api_settings(UserSettings::default(), &chosen);
        assert_eq!(merged.local_model_choice("ja"), Some(kiku_components::NEMOTRON_JA), "the model choice is owned by select_local_model");
        let mut mt = current.clone();
        mt.translation_local_model = kiku_components::FIREFOX_TRANSLATIONS.into();
        let merged = keep_api_settings(UserSettings::default(), &mt);
        assert_eq!(
            merged.local_translation_model(),
            kiku_components::FIREFOX_TRANSLATIONS,
            "the translation model choice is owned by select_translation_model"
        );
        let mut tts = current.clone();
        tts.tts_engine = "Windows".into();
        tts.tts_voices.insert("zh".into(), "Huihui".into());
        let merged = keep_api_settings(UserSettings::default(), &tts);
        assert_eq!(merged.tts_engine, "Windows");
        assert_eq!(merged.tts_voice_choice("zh"), Some("Huihui"));
    }

    const WEAK: CpuFacts = CpuFacts { physical_cores: 4, logical_cores: 8, vnni: false };

    struct Disk(tempfile::TempDir, ModelCatalog);

    impl Disk {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let catalog = ModelCatalog::new(Some(dir.path().to_path_buf()));
            Self(dir, catalog)
        }

        fn put(&self, id: &str) {
            let entry = ModelCatalog::find(id).unwrap();
            let folder = self.0.path().join(&entry.install_dir);
            std::fs::create_dir_all(&folder).unwrap();
            for f in &entry.files {
                std::fs::write(folder.join(&f.name), b"x").unwrap();
            }
        }

        fn remove(&self, id: &str) {
            std::fs::remove_dir_all(self.0.path().join(ModelCatalog::find(id).unwrap().install_dir)).unwrap();
        }

        /// What `download_model` does around the download.
        fn download(&self, s: &mut UserSettings, id: &str) -> bool {
            let entry = ModelCatalog::find(id).unwrap();
            let before = working_models(s, &self.1, &entry);
            self.put(id);
            choose_after_install(s, &self.1, &entry, &before)
        }

        fn view(&self, s: &UserSettings) -> LocalModelChoices {
            local_choices(s, &self.1, WEAK)
        }
    }

    fn row<'a>(view: &'a LocalModelChoices, code: &str) -> &'a LanguageModels {
        view.languages.iter().find(|l| l.code == code).unwrap()
    }

    fn langs(list: &[&str]) -> Vec<String> {
        list.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn uninstall_rules_protect_what_is_in_use() {
        use kiku_components::{FIREFOX_TRANSLATIONS, M2M100_418M, PARAKEET_JA, SILERO_VAD, SPEAKER_CAMPPLUS};
        let entry = |id: &str| ModelCatalog::find(id).unwrap();
        let mut s = UserSettings::default();
        assert!(uninstall_allowed(&s, &entry(SILERO_VAD), false, false).is_err(), "the VAD is required");
        assert!(uninstall_allowed(&s, &entry(SPEAKER_CAMPPLUS), false, false).is_ok());
        s.local_models.insert("ja".into(), PARAKEET_JA.into());
        for model in ModelCatalog::entries_of(ComponentKind::LocalAsrModel) {
            let id = &model.component_id;
            assert!(uninstall_allowed(&s, &model, false, false).is_ok(), "{id}: even the chosen model");
            assert!(uninstall_allowed(&s, &model, true, false).is_err(), "{id}: never during a meeting");
            assert!(uninstall_allowed(&s, &model, false, true).is_err(), "{id}: never while a session uses it");
        }
        assert!(uninstall_allowed(&s, &entry(M2M100_418M), false, false).is_ok());
        s.translation_engine = "Local".into();
        assert!(uninstall_allowed(&s, &entry(M2M100_418M), false, false).is_err(), "local translation uses it");
        assert!(uninstall_allowed(&s, &entry(FIREFOX_TRANSLATIONS), false, false).is_ok(), "the other engine is not in use");
        s.translation_local_model = FIREFOX_TRANSLATIONS.into();
        assert!(uninstall_allowed(&s, &entry(M2M100_418M), false, false).is_ok(), "M2M100 is no longer the active model");
        assert!(uninstall_allowed(&s, &entry(FIREFOX_TRANSLATIONS), false, false).is_err(), "Firefox is the active model");
        use kiku_components::SUPERTONIC_3;
        assert!(uninstall_allowed(&s, &entry(SUPERTONIC_3), false, false).is_ok());
        s.tts_engine = "TtsModel".into();
        s.normalize();
        assert!(uninstall_allowed(&s, &entry(SUPERTONIC_3), false, false).is_err(), "local TTS uses it");
    }

    #[test]
    fn a_choice_is_stored_under_its_models_language_and_the_streaming_models_are_only_recommended() {
        use kiku_components::{NEMOTRON_EN, PARAKEET_EN, PARAKEET_JA, XASR_ZH, XASR_ZH_STREAMING};
        let disk = Disk::new();
        let mut s = UserSettings::default();
        assert!(choose_local_model(&mut s, &disk.1, NEMOTRON_EN, None).is_err(), "not installed");
        disk.put(XASR_ZH_STREAMING);
        disk.put(NEMOTRON_EN);
        choose_local_model(&mut s, &disk.1, XASR_ZH_STREAMING, Some(&langs(&["zh"]))).unwrap();
        choose_local_model(&mut s, &disk.1, " nemotron-speech-streaming-en-0.6b-560ms ", None).unwrap();
        assert_eq!(s.local_model_choice("zh"), Some(XASR_ZH_STREAMING));
        assert_eq!(s.local_model_choice("en"), Some(NEMOTRON_EN));
        assert!(choose_local_model(&mut s, &disk.1, "silero-vad", None).is_err());
        assert!(choose_local_model(&mut s, &disk.1, "whisper", None).is_err());

        let empty = Disk::new();
        let view = empty.view(&s);
        assert_eq!(view.chosen["ja"], PARAKEET_JA, "never chosen: the offline default");
        assert_eq!((view.chosen["en"].as_str(), view.chosen["zh"].as_str()), (NEMOTRON_EN, XASR_ZH_STREAMING));
        assert!(!view.recommend_streaming);
        assert!(view.active.is_empty(), "nothing installed: no language is available");
        let strong = CpuFacts { physical_cores: 8, logical_cores: 16, vnni: true };
        let view = local_choices(&UserSettings::default(), &empty.1, strong);
        assert!(view.recommend_streaming);
        assert_eq!((view.chosen["en"].as_str(), view.chosen["zh"].as_str()), (PARAKEET_EN, XASR_ZH), "a recommendation never switches the model");
    }

    #[test]
    fn choices_list_every_language_and_only_installed_ones_are_active() {
        use kiku_components::{PARAKEET_JA, SENSEVOICE_SMALL, WHISPER_SMALL, WHISPER_TURBO};
        let disk = Disk::new();
        disk.put(SENSEVOICE_SMALL);
        disk.put(PARAKEET_JA);
        let view = disk.view(&UserSettings::default());
        assert_eq!(view.languages.iter().map(|l| l.code).collect::<Vec<_>>(), kiku_core::LOCAL_LANGUAGES);
        assert_eq!(view.active.keys().map(String::as_str).collect::<Vec<_>>(), ["en", "ja", "ko", "yue", "zh"]);
        assert_eq!(row(&view, "ja").installed_ids, [PARAKEET_JA, SENSEVOICE_SMALL]);
        assert_eq!(row(&view, "ja").active_id.as_deref(), Some(PARAKEET_JA));
        assert!(row(&view, "yue").model_ids.iter().any(|i| i == WHISPER_TURBO));
        assert!(!row(&view, "yue").model_ids.iter().any(|i| i == WHISPER_SMALL));
        let json = serde_json::to_value(&view).unwrap();
        for key in ["chosen", "active", "recommendStreaming", "cpu", "languages"] {
            assert!(json.get(key).is_some(), "{key}");
        }
        let th = &json["languages"][15];
        assert_eq!(th["code"], "th");
        assert!(th["modelIds"].as_array().unwrap().len() > 1);
        assert_eq!(th["installedIds"], serde_json::json!([]));
        assert!(th.get("activeId").unwrap().is_null());
    }

    #[test]
    fn a_multilingual_model_is_chosen_for_some_or_all_of_its_languages() {
        use kiku_components::SENSEVOICE_SMALL;
        let disk = Disk::new();
        disk.put(SENSEVOICE_SMALL);
        let mut s = UserSettings::default();
        assert!(choose_local_model(&mut s, &disk.1, SENSEVOICE_SMALL, Some(&langs(&["ko", "fr"]))).is_err());
        assert!(choose_local_model(&mut s, &disk.1, SENSEVOICE_SMALL, Some(&langs(&["auto"]))).is_err());
        assert!(choose_local_model(&mut s, &disk.1, SENSEVOICE_SMALL, Some(&[])).is_err());
        assert!(s.local_models.is_empty(), "a refused request changes nothing");
        choose_local_model(&mut s, &disk.1, SENSEVOICE_SMALL, Some(&langs(&["ko", "zh-CN"]))).unwrap();
        assert_eq!(s.local_models.keys().map(String::as_str).collect::<Vec<_>>(), ["ko", "zh"]);
        choose_local_model(&mut s, &disk.1, SENSEVOICE_SMALL, None).unwrap();
        assert_eq!(s.local_models.keys().map(String::as_str).collect::<Vec<_>>(), ["en", "ja", "ko", "yue", "zh"]);
    }

    #[test]
    fn every_model_family_can_be_selected() {
        let disk = Disk::new();
        for model in ModelCatalog::entries_of(ComponentKind::LocalAsrModel) {
            disk.put(&model.component_id);
            let mut s = UserSettings::default();
            choose_local_model(&mut s, &disk.1, &model.component_id, None).unwrap();
            let view = disk.view(&s);
            for language in &model.languages {
                assert_eq!(view.active[language], model.component_id, "{language}");
            }
        }
    }

    #[test]
    fn an_install_fills_languages_without_a_working_choice_and_keeps_the_rest() {
        use kiku_components::{NEMOTRON_JA, PARAKEET_JA, SENSEVOICE_SMALL, TINYASR_EN, WHISPER_SMALL, WHISPER_TINY};
        let disk = Disk::new();
        let mut s = UserSettings::default();
        disk.put(PARAKEET_JA); // in use without a stored choice, as in older settings
        disk.put(TINYASR_EN);
        s.local_models.insert("en".into(), TINYASR_EN.into());
        s.local_models.insert("zh".into(), kiku_components::XASR_ZH.into()); // chosen but missing
        assert!(disk.download(&mut s, SENSEVOICE_SMALL));
        assert_eq!(s.local_model_choice("ja"), Some(PARAKEET_JA));
        assert_eq!(s.local_model_choice("en"), Some(TINYASR_EN));
        for l in ["zh", "ko", "yue"] {
            assert_eq!(s.local_model_choice(l), Some(SENSEVOICE_SMALL), "{l}");
        }
        assert!(!disk.download(&mut s, SENSEVOICE_SMALL), "updating an installed model changes nothing");
        // A model that would rank first does not displace a working one.
        disk.put(WHISPER_TINY);
        assert!(disk.download(&mut s, WHISPER_SMALL));
        assert_eq!(s.local_model_choice("th"), Some(WHISPER_TINY));
        assert_eq!(s.local_model_choice("ko"), Some(SENSEVOICE_SMALL));
        assert!(!disk.download(&mut s, NEMOTRON_JA));
        assert!(!disk.download(&mut s, kiku_components::SILERO_VAD));
    }

    #[test]
    fn removing_the_active_model_falls_back_and_never_switches_to_the_api() {
        use kiku_components::SENSEVOICE_SMALL;
        let disk = Disk::new();
        let mut s = UserSettings { caption_mode: kiku_core::CaptionMode::LocalCtc, local_recognition_language: "ko".into(), ..UserSettings::default() };
        disk.download(&mut s, "tinyasr-ko");
        disk.download(&mut s, SENSEVOICE_SMALL);
        assert_eq!(disk.view(&s).active["ko"], "tinyasr-ko");
        disk.remove("tinyasr-ko");
        assert_eq!(disk.view(&s).active["ko"], SENSEVOICE_SMALL);
        disk.remove(SENSEVOICE_SMALL);
        let view = disk.view(&s);
        assert!(view.active.is_empty() && row(&view, "ko").active_id.is_none());
        assert!(crate::state::require_live_model(&s, &disk.1).is_err());
        assert_eq!((s.caption_mode, s.local_recognition_language.as_str()), (kiku_core::CaptionMode::LocalCtc, "ko"));
    }
}
