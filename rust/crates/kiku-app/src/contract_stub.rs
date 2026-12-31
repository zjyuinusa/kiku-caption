//! TEMP contract stub: a minimal stand-in for the multilingual model choice backend, so the UI
//! can be tried before that backend is merged. Drop this file with its commit.

use crate::state::AppState;
use kiku_components::{ComponentKind, CpuFacts, InstallProgress, MarketModel, ModelCatalog};
use kiku_config::UserSettings;
use serde::Serialize;
use std::collections::BTreeMap;
use tauri::{AppHandle, Emitter, State};
use tokio_util::sync::CancellationToken;

const LANGUAGES: [&str; 17] = ["zh", "en", "ja", "ko", "yue", "es", "fr", "de", "pt", "it", "ru", "ar", "hi", "id", "vi", "th", "tr"];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Language {
    code: String,
    model_ids: Vec<String>,
    installed_ids: Vec<String>,
    active_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Choices {
    chosen: BTreeMap<String, String>,
    active: BTreeMap<String, String>,
    recommend_streaming: bool,
    cpu: CpuFacts,
    languages: Vec<Language>,
}

fn caption_models(state: &AppState) -> Vec<MarketModel> {
    let Some(market) = state.coordinator.market() else { return Vec::new() };
    market.view(&state.coordinator).models.into_iter().filter(|m| m.kind == "asr" && !m.needs_newer_app).collect()
}

fn languages(models: &[MarketModel], chosen: &BTreeMap<String, String>) -> Vec<Language> {
    LANGUAGES
        .iter()
        .map(|code| {
            let here: Vec<&MarketModel> = models.iter().filter(|m| m.languages.iter().any(|l| l == code)).collect();
            let installed: Vec<String> = here.iter().filter(|m| m.installed).map(|m| m.id.clone()).collect();
            let active = chosen.get(*code).filter(|c| installed.contains(c)).or(installed.first()).cloned();
            Language { code: code.to_string(), model_ids: here.iter().map(|m| m.id.clone()).collect(), installed_ids: installed, active_id: active }
        })
        .collect()
}

fn choices(state: &AppState) -> Choices {
    let chosen = state.settings().local_models;
    let languages = languages(&caption_models(state), &chosen);
    let cpu = CpuFacts::detect();
    let active = languages.iter().filter_map(|l| Some((l.code.clone(), l.active_id.clone()?))).collect();
    Choices { chosen, active, recommend_streaming: cpu.recommends_streaming(), cpu, languages }
}

#[tauri::command(rename = "local_model_choices")]
pub(crate) fn stub_local_model_choices(state: State<AppState>) -> Choices {
    choices(&state)
}

#[tauri::command(rename = "select_local_model")]
pub(crate) fn stub_select_local_model(state: State<AppState>, component_id: String, languages: Option<Vec<String>>) -> Result<Choices, String> {
    let model = caption_models(&state).into_iter().find(|m| m.id == component_id).ok_or("未知的本地识别模型。")?;
    if !model.installed {
        return Err("请先下载这个模型，再选用。".into());
    }
    let wanted = languages.unwrap_or_else(|| model.languages.clone());
    if let Some(bad) = wanted.iter().find(|l| !model.languages.contains(l)) {
        return Err(format!("这个模型不支持 {bad}。"));
    }
    let mut settings = state.settings();
    for l in wanted {
        settings.local_models.insert(l, model.id.clone());
    }
    state.store_settings(settings)?;
    Ok(choices(&state))
}

#[tauri::command(rename = "download_model")]
pub(crate) async fn stub_download_model(app: AppHandle, state: State<'_, AppState>, which: String) -> Result<(), String> {
    let before = languages(&caption_models(&state), &state.settings().local_models);
    let cancel = CancellationToken::new();
    *state.download_cancel.lock().unwrap_or_else(|p| p.into_inner()) = cancel.clone();
    let id = which.clone();
    let progress = move |p: InstallProgress| {
        let _ = app.emit("model-progress", serde_json::json!({ "which": id, "progress": p }));
    };
    state.coordinator.install_by_id(&which, &progress, &cancel).await.map_err(|e| format!("{}: {e}", e.code()))?;
    if let Some(model) = caption_models(&state).into_iter().find(|m| m.id == which) {
        let mut settings = state.settings();
        for l in &model.languages {
            // A language that already had a working model keeps it.
            let working = before.iter().find(|b| &b.code == l).and_then(|b| b.active_id.clone());
            settings.local_models.insert(l.clone(), working.unwrap_or_else(|| model.id.clone()));
        }
        state.store_settings(settings)?;
    }
    Ok(())
}

fn uninstall_allowed(settings: &UserSettings, kind: ComponentKind, meeting: bool) -> Result<(), String> {
    if meeting {
        return Err("会议进行中，结束后再卸载模型。".into());
    }
    match kind {
        ComponentKind::VadModel => Err("语音切分模型（VAD）是必需组件，不能卸载。".into()),
        ComponentKind::TranslationModel if settings.uses_local_translation() => Err("翻译引擎正在使用本地模型，请先切换到云端 API 再卸载。".into()),
        _ => Ok(()),
    }
}

#[tauri::command(rename = "uninstall_model")]
pub(crate) fn stub_uninstall_model(state: State<AppState>, component_id: String) -> Result<(), String> {
    let entry = ModelCatalog::find(&component_id).ok_or("未知的模型。")?;
    uninstall_allowed(&state.settings(), entry.kind, crate::host::live_session_id(&state).is_some())?;
    if entry.kind == ComponentKind::TranslationModel {
        state.local_mt.unload();
    }
    state.coordinator.uninstall(&entry).map_err(|e| format!("{}: {e}", e.code()))?;
    state.schedule_prewarm();
    Ok(())
}
