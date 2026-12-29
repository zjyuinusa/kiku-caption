//! 浏览器插件连接: the `kiku-bridge` server inside the app. Off by default; Settings → 浏览器插件
//! turns it on. It binds 127.0.0.1 only, admits the allowed extension IDs with the pairing token
//! (a DPAPI secret), captions tab audio with the configured caption engine and translates with the
//! translation feature. Keys never leave the app; extension captions are not saved.
//!
//! Meetings come first: starting a meeting ends a running extension audio session, and none can
//! start while a meeting is running (one recognizer at a time on this hardware).

use crate::minutes::glossary_of;
use crate::state::AppState;
use async_trait::async_trait;
use kiku_ai::{ChatClient, Glossary};
use kiku_bridge::{BackendInfo, BridgeBackend, BridgeConfig, BridgeError, BridgeHandle, CaptionStart, Limits, TranslatorHandle};
use kiku_config::api::Feature;
use kiku_core::CaptionMode;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};

type Res<T> = Result<T, String>;

/// The running server (if any) and why the last start failed.
#[derive(Default)]
pub struct BridgeRuntime {
    handle: Mutex<Option<BridgeHandle>>,
    error: Mutex<String>,
}

struct AppBackend {
    app: AppHandle,
    /// One HTTP client for every extension translation (reads the live translation settings).
    client: Arc<ChatClient>,
}

#[async_trait]
impl BridgeBackend for AppBackend {
    fn info(&self) -> BackendInfo {
        let settings = self.app.state::<AppState>().settings();
        match settings.caption_mode {
            CaptionMode::LocalCtc => BackendInfo { mode: "local".into(), languages: kiku_core::LOCAL_LANGUAGES.iter().map(|l| l.to_string()).collect() },
            CaptionMode::LlmApi => BackendInfo { mode: "api".into(), languages: ["auto", "ja", "en", "zh", "ko"].iter().map(|l| l.to_string()).collect() },
        }
    }

    fn audio_unavailable(&self) -> Option<String> {
        let state = self.app.state::<AppState>();
        if !state.machine.can_start() {
            return Some("a KikuCaption meeting is running".into());
        }
        None
    }

    async fn start_captions(&self, language: &str) -> Result<CaptionStart, BridgeError> {
        let state = self.app.state::<AppState>();
        let (engine, language, guard) = state.bridge_engine(language).await.map_err(|e| BridgeError::new("engine_unavailable", e))?;
        Ok(CaptionStart { engine, language, lease: Some(Box::new(guard)) })
    }

    fn translator(&self) -> Option<TranslatorHandle> {
        let state = self.app.state::<AppState>();
        if !state.feature_status(&state.settings(), Feature::Translation).ready() {
            return None;
        }
        let model = state.api.read().unwrap_or_else(|p| p.into_inner()).model.clone();
        let dictionaries = state.dictionaries.clone();
        Some(TranslatorHandle {
            translator: self.client.clone(),
            model,
            // The active dictionary of the caption's language, as in a meeting without materials.
            glossary: Arc::new(move |language: &str| {
                let tag = kiku_core::language_tag(language);
                if !kiku_config::dictionary::is_supported_language(&tag) {
                    return Glossary::default();
                }
                let profile = dictionaries.active_profile(&tag);
                glossary_of(&profile.hotwords, &profile.misheard, &[])
            }),
        })
    }
}

/// What the settings page shows. The token is the pairing code the user copies into the extension;
/// it grants access to this computer's captioning only, never to API keys.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BridgeView {
    pub enabled: bool,
    pub running: bool,
    pub port: u16,
    pub token: String,
    pub extension_ids: Vec<String>,
    pub default_extension_id: String,
    pub clients: usize,
    pub audio_active: bool,
    pub error: String,
}

/// The pairing token, created on first use. A token that no longer decrypts is reported, not
/// replaced: the user regenerates it explicitly.
fn token(state: &AppState) -> Res<String> {
    match state.secrets.read_bridge_token() {
        Ok(Some(t)) if !t.trim().is_empty() => Ok(t),
        Ok(_) => {
            let t = kiku_bridge::generate_token();
            state.secrets.save_bridge_token(&t).map_err(|e| e.to_string())?;
            Ok(t)
        }
        Err(e) => Err(format!("配对码无法读取：{e} 请点「重新生成」。")),
    }
}

fn view(app: &AppHandle) -> BridgeView {
    let state = app.state::<AppState>();
    let runtime = app.state::<BridgeRuntime>();
    let settings = state.settings();
    let status = runtime.handle.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|h| h.status());
    let (token, token_error) = match token(&state) {
        Ok(t) => (t, String::new()),
        Err(e) => (String::new(), e),
    };
    let error = runtime.error.lock().unwrap_or_else(|p| p.into_inner()).clone();
    BridgeView {
        enabled: settings.browser_bridge_enabled,
        running: status.is_some(),
        port: settings.browser_bridge_port,
        token,
        extension_ids: settings.browser_bridge_extension_ids.clone(),
        default_extension_id: kiku_bridge::EXTENSION_ID.into(),
        clients: status.as_ref().map_or(0, |s| s.clients),
        audio_active: status.as_ref().is_some_and(|s| s.audio_active),
        error: if error.is_empty() { token_error } else { error },
    }
}

/// Stops the server if it runs, then starts it again when the setting is on.
async fn restart(app: &AppHandle) {
    let runtime = app.state::<BridgeRuntime>();
    let old = runtime.handle.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some(old) = old {
        old.shutdown().await;
    }
    *runtime.error.lock().unwrap_or_else(|p| p.into_inner()) = String::new();
    let state = app.state::<AppState>();
    let settings = state.settings();
    if !settings.browser_bridge_enabled {
        return;
    }
    let result = async {
        let token = token(&state)?;
        let backend = Arc::new(AppBackend {
            app: app.clone(),
            client: Arc::new(ChatClient::new(state.api.clone(), state.feature_keys(Feature::Translation))),
        });
        let config = BridgeConfig {
            port: settings.browser_bridge_port,
            token,
            allowed_extensions: settings.browser_bridge_extension_ids.clone(),
            limits: Limits::default(),
            server_name: format!("KikuCaption {}", env!("CARGO_PKG_VERSION")),
        };
        kiku_bridge::start(config, backend)
            .await
            .map_err(|e| format!("无法监听 127.0.0.1:{}：{e}", settings.browser_bridge_port))
    }
    .await;
    match result {
        Ok(handle) => *runtime.handle.lock().unwrap_or_else(|p| p.into_inner()) = Some(handle),
        Err(e) => {
            tracing::warn!(error = %e, "browser bridge did not start");
            *runtime.error.lock().unwrap_or_else(|p| p.into_inner()) = e;
        }
    }
}

/// Called once at startup: starts the server when the user turned it on earlier.
pub async fn auto_start(app: &AppHandle) {
    if app.state::<AppState>().settings().browser_bridge_enabled {
        restart(app).await;
    }
}

/// A meeting is starting: end the extension's audio session (the meeting gets the recognizer).
pub fn on_meeting_start(app: &AppHandle) {
    if let Some(runtime) = app.try_state::<BridgeRuntime>()
        && let Some(handle) = runtime.handle.lock().unwrap_or_else(|p| p.into_inner()).as_ref()
    {
        handle.stop_audio("meeting_started");
    }
}

/// Process exit: close the listener and every connection.
pub fn shutdown(app: &AppHandle) {
    if let Some(runtime) = app.try_state::<BridgeRuntime>() {
        drop(runtime.handle.lock().unwrap_or_else(|p| p.into_inner()).take());
    }
}

#[tauri::command]
pub(crate) fn bridge_status(app: AppHandle) -> BridgeView {
    view(&app)
}

/// Saves the switch, port and allowed IDs, and restarts the server with them.
#[tauri::command]
pub(crate) async fn bridge_configure(app: AppHandle, state: State<'_, AppState>, enabled: bool, port: u16, extension_ids: String) -> Res<BridgeView> {
    let (ids, rejected) = kiku_bridge::parse_extension_ids(&extension_ids);
    if !rejected.is_empty() {
        return Err(format!("不是插件 ID（32 个 a–p 字母）：{}", rejected.join(", ")));
    }
    if ids.is_empty() && enabled {
        return Err("至少要允许一个插件 ID。".into());
    }
    if port < 1024 {
        return Err("端口必须在 1024–65535 之间。".into());
    }
    let mut settings = state.settings();
    settings.browser_bridge_enabled = enabled;
    settings.browser_bridge_port = port;
    settings.browser_bridge_extension_ids = ids;
    state.store_settings(settings)?;
    restart(&app).await;
    Ok(view(&app))
}

/// A new pairing token; every paired extension must be paired again.
#[tauri::command]
pub(crate) fn bridge_regenerate_token(app: AppHandle, state: State<'_, AppState>) -> Res<BridgeView> {
    let t = kiku_bridge::generate_token();
    state.secrets.save_bridge_token(&t).map_err(|e| e.to_string())?;
    if let Some(handle) = app.state::<BridgeRuntime>().handle.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        handle.set_token(&t);
    }
    Ok(view(&app))
}

#[cfg(test)]
mod tests {
    #[test]
    fn config_defaults_match_the_bridge() {
        assert_eq!(kiku_config::user::BROWSER_EXTENSION_ID, kiku_bridge::EXTENSION_ID);
        assert_eq!(kiku_config::user::BROWSER_BRIDGE_PORT, kiku_bridge::DEFAULT_PORT);
        assert!(kiku_bridge::valid_extension_id(kiku_bridge::EXTENSION_ID));
    }
}
