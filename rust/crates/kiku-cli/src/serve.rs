//! `kiku-cli serve`: the browser extension bridge without the desktop UI. Same server
//! (`kiku-bridge`) as the app's 「浏览器插件连接」; captions come from the local model of the
//! requested language, translation from the translation settings the CLI resolves (flags,
//! environment, or `--use-app-settings`). Nothing is saved.

use crate::config::num_threads;
use crate::error::CliError;
use crate::local::{LocalHotwords, LocalModels, local_transcriber};
use crate::realtime::silero_factory;
use async_trait::async_trait;
use kiku_bridge::{BackendInfo, BridgeBackend, BridgeConfig, BridgeError, CaptionStart, Limits, TranslatorHandle};
use kiku_sherpa::SherpaRuntime;
use kiku_speech::{CaptionEngine, LocalVadOptions, LocalVadPipeline, OfflineTranscriber};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) struct ServeJob {
    pub port: u16,
    pub allow_extensions: Vec<String>,
    /// From `KIKU_BRIDGE_TOKEN`; generated when absent.
    pub token: Option<String>,
    /// Stop after this many seconds (scripted tests); `None` runs until the process is ended.
    pub run_for: Option<f64>,
    pub runtime_dir: PathBuf,
    pub models: LocalModels,
    pub vad: PathBuf,
    pub hotwords: LocalHotwords,
    pub translator: Option<TranslatorHandle>,
}

struct CliBackend {
    runtime: Arc<SherpaRuntime>,
    models: LocalModels,
    vad: PathBuf,
    hotwords: LocalHotwords,
    languages: Vec<String>,
    /// One loaded model per language, kept between sessions.
    loaded: Mutex<HashMap<String, Arc<dyn OfflineTranscriber>>>,
    translator: Option<TranslatorHandle>,
}

#[async_trait]
impl BridgeBackend for CliBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo { mode: "local".into(), languages: self.languages.clone() }
    }

    async fn start_captions(&self, language: &str) -> Result<CaptionStart, BridgeError> {
        let tag = kiku_core::language_tag(language);
        let language = if tag == "auto" { self.languages.first().cloned().unwrap_or_else(|| "ja".into()) } else { tag };
        if !self.languages.contains(&language) {
            return Err(BridgeError::new("unsupported_language", format!("no local model for {language}")));
        }
        let cached = self.loaded.lock().unwrap_or_else(|p| p.into_inner()).get(&language).cloned();
        let transcriber = match cached {
            Some(t) => t,
            None => {
                let (runtime, models, hotwords, lang) = (self.runtime.clone(), self.models.clone(), self.hotwords.clone(), language.clone());
                let started = Instant::now();
                let t = tokio::task::spawn_blocking(move || local_transcriber(&runtime, &models, &lang, &hotwords))
                    .await
                    .map_err(|e| BridgeError::new("internal", e.to_string()))?
                    .map_err(|e| BridgeError::new("model_not_found", e.to_string()))?;
                eprintln!("serve: loaded the {language} model in {} ms", started.elapsed().as_millis());
                self.loaded.lock().unwrap_or_else(|p| p.into_inner()).insert(language.clone(), t.clone());
                t
            }
        };
        let vad = kiku_speech::split_long_speech(silero_factory(&self.runtime, self.vad.clone()), crate::commands::split_options());
        let pipeline = LocalVadPipeline::new(transcriber, vad).with_options(LocalVadOptions::default());
        Ok(CaptionStart { engine: CaptionEngine::Local(pipeline), language, lease: None })
    }

    fn translator(&self) -> Option<TranslatorHandle> {
        self.translator.clone()
    }
}

/// Languages whose local model files are all present.
fn installed_languages(models: &LocalModels) -> Vec<String> {
    kiku_core::LOCAL_LANGUAGES
        .iter()
        .filter(|lang| models.entry(lang).is_ok_and(|entry| models.files(&entry).iter().all(|f| f.is_file())))
        .map(|l| l.to_string())
        .collect()
}

pub(crate) async fn run(job: ServeJob) -> Result<(), CliError> {
    for path in [&job.runtime_dir, &job.vad] {
        if !path.exists() {
            return Err(CliError::new(format!("找不到：{}", path.display())));
        }
    }
    let languages = installed_languages(&job.models);
    if languages.is_empty() {
        return Err(CliError::new(format!("{} 下没有任何本地识别模型。", job.models.model_dir.display())));
    }
    let runtime = SherpaRuntime::load(&job.runtime_dir)?;
    let (mut ids, rejected) = kiku_bridge::parse_extension_ids(&job.allow_extensions.join(","));
    if !rejected.is_empty() {
        return Err(CliError::new(format!("不是插件 ID：{}", rejected.join(", "))));
    }
    if ids.is_empty() {
        ids.push(kiku_bridge::EXTENSION_ID.to_string());
    }
    let token = match job.token.filter(|t| !t.trim().is_empty()) {
        Some(t) if kiku_bridge::auth::normalize_token(&t).len() >= 16 => t,
        Some(_) => return Err(CliError::new("KIKU_BRIDGE_TOKEN 太短（至少 16 个字母或数字）。")),
        None => kiku_bridge::generate_token(),
    };
    let backend = Arc::new(CliBackend {
        runtime,
        models: job.models,
        vad: job.vad,
        hotwords: job.hotwords,
        languages: languages.clone(),
        loaded: Mutex::new(HashMap::new()),
        translator: job.translator,
    });
    let translation = backend.translator.is_some();
    let handle = kiku_bridge::start(
        BridgeConfig {
            port: job.port,
            token: token.clone(),
            allowed_extensions: ids.clone(),
            limits: Limits::default(),
            server_name: format!("kiku-cli {}", env!("CARGO_PKG_VERSION")),
        },
        backend,
    )
    .await
    .map_err(|e| CliError::new(format!("无法监听 127.0.0.1:{}：{e}", job.port)))?;
    eprintln!("serve: ws://{} (threads {})", handle.local_addr(), num_threads());
    eprintln!("serve: 配对码 {token}");
    eprintln!("serve: 允许的插件 {}", ids.join(", "));
    eprintln!("serve: 本地识别语言 {}；翻译 {}", languages.join(", "), if translation { "可用" } else { "未配置" });
    eprintln!("serve: 按 Ctrl+C 结束。");

    let deadline = job.run_for.map(|s| Instant::now() + Duration::from_secs_f64(s.max(0.0)));
    let mut last = handle.status();
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = handle.status();
        if (now.clients, now.audio_active) != (last.clients, last.audio_active) {
            eprintln!("serve: {} 个插件已连接，标签页音频 {}", now.clients, if now.audio_active { "进行中" } else { "空闲" });
        }
        last = now;
        if deadline.is_some_and(|d| Instant::now() >= d) {
            break;
        }
    }
    handle.shutdown().await;
    Ok(())
}
