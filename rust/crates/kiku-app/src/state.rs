//! Composition root: the long-lived services shared by the Tauri commands.

use kiku_ai::translation::QueueTiming;
use kiku_ai::{
    ApiSegmentTranscriber, ApiSettings, ChatClient, GlossaryProvider, KeySource, LocalEngine, LocalTranslator, RealtimeAsr,
    RoutingTranslator, SharedSettings, TranslationQueue, Translator,
};
use kiku_config::api::{resolve_feature, Feature, LegacyDefaults, ResolvedFeature};
use kiku_components::{
    model_directory, probe_sherpa_runtime, sherpa_runtime_dir, ModelCatalog, ModelCatalogEntry, ModelDownloadCoordinator,
    ModelDownloadOptions, ModelLease, ModelUsageRegistry, ReqwestTransport, SecureDownloader, FIREFOX_TRANSLATIONS, SILERO_VAD,
    SPEAKER_CAMPPLUS,
};
use kiku_config::{user_data_dir, AppConfig, DictionaryStore, SecretStore, UserSettings, UserSettingsStore};
use kiku_core::session::SessionStateMachine;
use kiku_core::CaptionMode;
use kiku_sherpa::{
    SherpaRuntime, SileroVad, SpeakerEmbedder as SherpaSpeaker, SpeakerEmbedderConfig, VadConfig,
};
use kiku_speech::{
    ApiPipelineOptions, CaptionEngine, FileBackend, LocalVadOptions, LocalVadPipeline, PauseCommits, PauseOptions,
    SegmentTranscriber, SegmentedApiPipeline, SpeakerConfig, SpeakerEmbedder, SpeakerNotify, SpeechError, SpeechOptions,
    SpeechOptionsProvider, SpeechRecognizerPrewarmer, StreamingApiPipeline, TranscriberLoader, VadFactory, VoiceActivityDetector,
};
use kiku_storage::{Exporter, SessionRecorder, StorageOptions, TranscriptStore};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use crate::host::Live;
use tauri::{AppHandle, Emitter};

/// Set once in `setup`, after the state is managed; background services emit through it.
pub type AppSlot = Arc<OnceLock<AppHandle>>;

/// sherpa-onnx loaded on first use from `<app>/tools/sherpa-onnx` and then shared.
struct SherpaSlot {
    dir: PathBuf,
    loaded: Mutex<Option<Arc<SherpaRuntime>>>,
}

impl SherpaSlot {
    fn new(dir: PathBuf) -> Self {
        Self { dir, loaded: Mutex::new(None) }
    }

    fn get(&self) -> Result<Arc<SherpaRuntime>, SpeechError> {
        let mut slot = self.loaded.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(rt) = slot.as_ref() {
            return Ok(Arc::clone(rt));
        }
        let rt = SherpaRuntime::load(&self.dir)?;
        tracing::info!(version = %rt.version(), "sherpa-onnx runtime loaded");
        *slot = Some(Arc::clone(&rt));
        Ok(rt)
    }
}

/// Counts in-flight recognition so a background prewarm does not load a second copy of the model.
struct InFlight(Arc<AtomicUsize>);

impl InFlight {
    fn acquire(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(counter))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Holds model leases and the in-flight count until a meeting or file transcription ends.
pub struct SpeechGuard {
    _leases: Vec<ModelLease>,
    _inflight: InFlight,
    /// The settings and the local model this session was resolved with, so the leased model is
    /// the one that loads.
    settings: UserSettings,
    model: Option<ModelCatalogEntry>,
}

/// Silero VAD settings from `appsettings.json`, copied so a file job can build detectors later.
#[derive(Clone, Copy)]
struct VadParams {
    threshold: f32,
    min_silence_ms: u32,
    min_speech_ms: u32,
    max_speech_seconds: f32,
}

/// A file transcription (the audio page) with its models kept leased.
pub struct FileJob {
    pub vad: VadFactory,
    pub backend: FileBackend,
    pub speakers: Option<SpeakerConfig>,
    _guard: SpeechGuard,
}

pub struct AppState {
    pub base: PathBuf,
    pub settings_store: UserSettingsStore,
    pub settings: Arc<Mutex<UserSettings>>,
    pub dictionaries: Arc<DictionaryStore>,
    pub secrets: Arc<SecretStore>,
    pub machine: SessionStateMachine,
    pub coordinator: ModelDownloadCoordinator,
    pub model_directory: PathBuf,
    pub storage_options: StorageOptions,
    pub storage: Arc<SessionRecorder>,
    pub store: Arc<TranscriptStore>,
    pub translation: Option<Arc<TranslationQueue>>,
    /// On-device M2M100; started on the first local translation.
    pub local_mt: Arc<LocalEngine>,
    /// On-device Supertonic; started on the first local synthesis.
    pub local_tts: Mutex<Option<kiku_voice::supertonic::SupertonicEngine>>,
    /// Live settings of the translation feature (its provider's URL, model, auth, ...).
    pub api: SharedSettings,
    /// Live settings of the speech-recognition feature (cloud API caption mode). With a streaming
    /// protocol this is the realtime WebSocket address.
    pub asr: SharedSettings,
    /// The same provider's segmented (one request per VAD segment) recognition: file
    /// transcription and the push-to-talk pipeline always use it, and captions do when the
    /// chosen protocol is not streaming.
    pub asr_segments: SharedSettings,
    /// Live settings of the meeting-summary feature.
    pub summary: SharedSettings,
    /// Live settings of the TTS feature.
    pub tts: SharedSettings,
    /// Live settings of push-to-talk speech translation. The voice session reads them.
    pub speech: SharedSettings,
    /// `Translation.MaxConcurrency` / `SourceLanguage` from appsettings.json.
    translation_defaults: (usize, String),
    pub live: Mutex<Option<Live>>,
    /// Voiceprints of the latest group meeting that is allowed to remember them.
    /// Kept after the meeting stops so a rename still enrolls, until the next such meeting.
    pub voices: Mutex<Option<Arc<crate::voice_memory::MeetingVoices>>>,
    pub download_cancel: Mutex<CancellationToken>,
    pub meter: kiku_audio::meter::LevelMeter,
    pub minimum_free_gb: f64,
    pub app: AppSlot,
    pub exporter: Arc<Exporter>,
    /// `Translation.Enabled` from appsettings.json (an admin default on top of the user toggle).
    pub translation_enabled_by_config: bool,
    /// `SentenceSplitEnabled`, read by every running VAD so a settings save applies at once.
    split_enabled: Arc<AtomicBool>,
    /// Startup crash-recovery outcome shown once on the home page (empty when nothing happened).
    pub recovery: Mutex<String>,
    pub wav_tool: Mutex<crate::audio_tools::WavTool>,
    sherpa: Arc<SherpaSlot>,
    loader: TranscriberLoader,
    prewarmer: Arc<SpeechRecognizerPrewarmer>,
    /// Local-mode partial re-decode interval (`Speech.PartialIntervalMs`).
    partial_interval: Duration,
    vad: VadParams,
    speaker_threshold: f32,
    max_speakers: usize,
    num_threads: i32,
    usage: Arc<ModelUsageRegistry>,
    inflight: Arc<AtomicUsize>,
}

impl AppState {
    pub fn open(base: &Path) -> Result<Self, String> {
        let config = match AppConfig::load(&base.join("appsettings.json")) {
            Ok(config) => config,
            Err(e) => {
                tracing::warn!(error = %e, "appsettings.json was not loaded; using defaults");
                AppConfig::default()
            }
        };
        let data = user_data_dir();
        let settings_store = UserSettingsStore::new(&data, base).map_err(|e| e.to_string())?;
        let mut settings = settings_store.load().settings;
        let secrets = Arc::new(SecretStore::new(&SecretStore::default_dir()).map_err(|e| e.to_string())?);
        let legacy = LegacyDefaults {
            translation_endpoint: config.translation.endpoint.clone(),
            translation_model: config.translation.model.clone(),
            translation_api_version: config.translation.api_version.clone(),
        };
        match kiku_config::api::migrate_legacy(&settings_store, &mut settings, &secrets, &legacy) {
            Ok(r) if r.migrated => tracing::info!(
                providers = r.providers,
                backup = r.backup.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
                unreadable = ?r.unreadable,
                "API settings migrated to provider profiles"
            ),
            Ok(_) => {}
            // The legacy settings stay as they are; the next start tries again.
            Err(e) => tracing::error!(error = %e, "API settings migration failed"),
        }

        // No shipped dictionary. An existing dictionaries.json is left as the user saved it.
        let dictionaries = Arc::new(DictionaryStore::open(&data, Default::default()).map_err(|e| e.to_string())?);

        let model_dir = model_directory(base, config.speech.model_directory.as_deref());
        let sherpa = Arc::new(SherpaSlot::new(sherpa_runtime_dir(base)));
        let loader = local_loader(sherpa.clone(), model_dir.clone());
        let prewarmer = Arc::new(SpeechRecognizerPrewarmer::new(loader.clone()));
        let partial_interval = Duration::from_millis(config.speech.partial_interval_ms.clamp(200, 5_000) as u64);

        let output = settings.output_directory.clone().unwrap_or_else(|| config.storage.output_directory.clone());
        let storage_options = StorageOptions {
            output_directory: output,
            base_directory: base.to_path_buf(),
            minimum_free_space_gb: config.storage.minimum_free_space_gb,
            ..StorageOptions::default()
        };
        let store = Arc::new(TranscriptStore::new(storage_options.resolve_database_path()));
        let exporter = Arc::new(Exporter::new(env!("CARGO_PKG_VERSION")));
        let storage = Arc::new(SessionRecorder::new(store.clone(), exporter.clone(), storage_options.clone()));

        let translation_defaults = (config.translation.max_concurrency.max(1) as usize, config.translation.source_language.clone());
        let shared = |feature| -> SharedSettings {
            let mut live = live_feature_settings(&settings, &secrets, feature);
            if feature == Feature::Translation {
                apply_translation_settings(&mut live, &settings, config.translation.enabled, &translation_defaults);
            }
            Arc::new(RwLock::new(live))
        };
        let (api, asr, summary, tts, speech) = (
            shared(Feature::Translation),
            shared(Feature::Asr),
            shared(Feature::Summary),
            shared(Feature::Tts),
            shared(Feature::SpeechTranslation),
        );
        let asr_segments = Arc::new(RwLock::new(segmented_asr_settings(&settings, &secrets)));
        let split_enabled = Arc::new(AtomicBool::new(settings.sentence_split_enabled));
        let settings = Arc::new(Mutex::new(settings));
        let keys: Arc<dyn KeySource> = Arc::new(FeatureKeys { feature: Feature::Translation, settings: settings.clone(), secrets: secrets.clone() });
        let app: AppSlot = Arc::new(OnceLock::new());
        let sink_app = app.clone();
        // Each translation job gets the spellings of its own meeting (active dictionary + the
        // meeting's temporary terms), resolved when the job runs.
        let glossary: GlossaryProvider = {
            let (store, dictionaries, settings) = (store.clone(), dictionaries.clone(), settings.clone());
            Arc::new(move |session_id| crate::minutes::session_glossary(&store, &dictionaries, &settings, session_id))
        };
        let local_mt = Arc::new(
            LocalEngine::new(sherpa.dir.join("onnxruntime.dll"), model_dir.join("m2m100-418m-int8"))
                .with_firefox(model_dir.join("firefox-translations")),
        );
        let route_settings = settings.clone();
        let model_settings = settings.clone();
        let local_translator = LocalTranslator::with_model(
            local_mt.clone(),
            Arc::new(move || model_settings.lock().unwrap_or_else(|p| p.into_inner()).local_translation_model().to_string()),
        );
        let translator: Arc<dyn Translator> = Arc::new(RoutingTranslator::new(
            Arc::new(ChatClient::new(api.clone(), keys)),
            local_translator,
            Arc::new(move || route_settings.lock().unwrap_or_else(|p| p.into_inner()).uses_local_translation()),
        ));
        let translation = Some(Arc::new(TranslationQueue::start(
            store.clone(),
            translator,
            api.clone(),
            QueueTiming::default(),
            Arc::new(move |outcome| {
                tracing::info!(state = %outcome.state, "translation job");
                if let Some(app) = sink_app.get() {
                    let _ = app.emit("translation", &crate::views::TranslationView::from(&outcome));
                }
            }),
            glossary,
        )));

        let downloader = SecureDownloader::new(Arc::new(ReqwestTransport::new().map_err(|e| e.to_string())?), config.model_download.max_redirects);
        let usage = Arc::new(ModelUsageRegistry::new());
        let coordinator = ModelDownloadCoordinator::new(
            ModelCatalog::new(Some(model_dir.clone())),
            downloader,
            usage.clone(),
            ModelDownloadOptions { enabled: config.model_download.enabled, max_redirects: config.model_download.max_redirects },
        )
        .with_market(Arc::new(kiku_components::ModelMarket::open(&data)));

        let state = Self {
            base: base.to_path_buf(),
            settings_store,
            settings,
            dictionaries,
            secrets,
            machine: SessionStateMachine::new(),
            coordinator,
            model_directory: model_dir,
            storage_options,
            storage,
            store,
            translation,
            local_mt,
            local_tts: Mutex::new(None),
            api,
            asr,
            asr_segments,
            summary,
            tts,
            speech,
            translation_defaults,
            live: Mutex::new(None),
            voices: Mutex::new(None),
            download_cancel: Mutex::new(CancellationToken::new()),
            meter: kiku_audio::meter::LevelMeter::default(),
            minimum_free_gb: config.storage.minimum_free_space_gb,
            app,
            exporter,
            translation_enabled_by_config: config.translation.enabled,
            split_enabled,
            recovery: Mutex::new(String::new()),
            wav_tool: Mutex::new(Default::default()),
            sherpa,
            loader,
            prewarmer,
            partial_interval,
            vad: VadParams {
                threshold: config.speech.vad_threshold,
                min_silence_ms: config.speech.vad_min_silence_ms.max(1) as u32,
                min_speech_ms: config.speech.vad_min_speech_ms.max(1) as u32,
                max_speech_seconds: config.speech.vad_max_speech_seconds as f32,
            },
            speaker_threshold: config.speech.speaker_threshold,
            max_speakers: config.speech.max_speakers.max(1) as usize,
            num_threads: config.speech.num_threads.max(1),
            usage,
            inflight: Arc::new(AtomicUsize::new(0)),
        };
        state.schedule_prewarm();
        Ok(state)
    }
}

impl AppState {
    pub fn settings(&self) -> UserSettings {
        self.settings.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Persists settings and pushes the translation and ASR ones into the live API settings.
    pub fn store_settings(&self, mut settings: UserSettings) -> Result<(), String> {
        settings.ui_language = kiku_core::normalize_ui_language(&settings.ui_language).into();
        settings.recognition_language = "auto".into();
        self.settings_store.save(&settings).map_err(|e| e.to_string())?;
        *self.settings.lock().unwrap_or_else(|p| p.into_inner()) = settings.clone();
        self.split_enabled.store(settings.sentence_split_enabled, Ordering::Relaxed);
        self.sync_api_settings(&settings);
        self.schedule_prewarm();
        if let Some(app) = self.app.get() {
            let _ = app.emit("settings-changed", &settings);
            crate::tray::sync(app);
        }
        Ok(())
    }

    /// Recomputes the live settings of every feature from the saved providers, feature choices and
    /// the DPAPI base URLs. Requests already in flight keep the values they read.
    pub(crate) fn sync_api_settings(&self, settings: &UserSettings) {
        for feature in Feature::ALL {
            let mut live = live_feature_settings(settings, &self.secrets, feature);
            if feature == Feature::Translation {
                apply_translation_settings(&mut live, settings, self.translation_enabled_by_config, &self.translation_defaults);
            }
            *self.feature_shared(feature).write().unwrap_or_else(|p| p.into_inner()) = live;
        }
        *self.asr_segments.write().unwrap_or_else(|p| p.into_inner()) = segmented_asr_settings(settings, &self.secrets);
    }

    pub(crate) fn feature_shared(&self, feature: Feature) -> &SharedSettings {
        match feature {
            Feature::Asr => &self.asr,
            Feature::Translation => &self.api,
            Feature::Summary => &self.summary,
            Feature::Tts => &self.tts,
            Feature::SpeechTranslation => &self.speech,
        }
    }

    /// Reads the key of the provider `feature` uses at request time (so a provider change
    /// applies to the next request).
    pub(crate) fn feature_keys(&self, feature: Feature) -> Arc<dyn KeySource> {
        Arc::new(FeatureKeys { feature, settings: self.settings.clone(), secrets: self.secrets.clone() })
    }

    /// Provider, address, model and key are all usable for `feature`.
    pub(crate) fn feature_status(&self, settings: &UserSettings, feature: Feature) -> FeatureStatus {
        if feature == Feature::Translation && settings.uses_local_translation() {
            let model = settings.local_translation_model();
            // The Firefox engine is native (no onnxruntime.dll); M2M100 needs the runtime.
            let runtime_ok = model.eq_ignore_ascii_case(FIREFOX_TRANSLATIONS) || self.runtime_present();
            let ok = runtime_ok && self.model_installed(model);
            return FeatureStatus { config_ok: ok, key_ok: true };
        }
        if feature == Feature::Tts && settings.uses_local_tts() {
            return FeatureStatus { config_ok: crate::tts::pipeline_tts_ready(self, settings), key_ok: true };
        }
        self.cloud_feature_status(settings, feature)
    }

    /// Cloud provider readiness only. Local TTS readiness must not call [`Self::feature_status`]:
    /// that path asks [`crate::tts::pipeline_tts_ready`], which would recurse when one language
    /// stays on the API and another uses a local engine.
    pub(crate) fn cloud_feature_status(&self, settings: &UserSettings, feature: Feature) -> FeatureStatus {
        let Some(resolved) = resolve(settings, feature) else { return FeatureStatus::default() };
        let live = live_feature_settings(settings, &self.secrets, feature);
        let scheme = if feature == Feature::Asr && resolved.asr_protocol.is_streaming() { "wss://" } else { "https://" };
        let config_ok = live.config_error.is_none() && live.endpoint.starts_with(scheme) && resolved.model_ok();
        let key_ok = resolved.provider.auth_mode == "None"
            || (self.secrets.has_provider_key(&resolved.provider.id) && self.secrets.read_provider_key(&resolved.provider.id).is_ok());
        FeatureStatus { config_ok, key_ok }
    }

    pub(crate) fn runtime_present(&self) -> bool {
        probe_sherpa_runtime(&self.sherpa.dir).is_complete()
    }

    pub(crate) fn runtime_dir(&self) -> PathBuf {
        self.sherpa.dir.clone()
    }

    pub(crate) fn model_installed(&self, id: &str) -> bool {
        ModelCatalog::find(id).is_some_and(|entry| self.coordinator.catalog().is_installed(&entry))
    }

    pub(crate) fn sherpa_runtime(&self) -> Result<Arc<SherpaRuntime>, String> {
        self.sherpa.get().map_err(|e| e.to_string())
    }

    /// Loads the runtime if it is not already loaded. A missing or wrong DLL is a clear error.
    pub(crate) async fn ensure_runtime(&self) -> Result<(), String> {
        let sherpa = self.sherpa.clone();
        tokio::task::spawn_blocking(move || sherpa.get())
            .await
            .map_err(|e| format!("语音识别运行库不可用：{e}"))?
            .map_err(|e| format!("语音识别运行库不可用：{e}"))?;
        Ok(())
    }

    /// The engine for the current settings, with a meeting's temporary terms (会前资料): they
    /// reach every engine exactly like the active dictionary's, for this meeting only. Local mode
    /// keeps the prewarmer; API mode does not.
    pub(crate) async fn caption_engine_with(
        &self,
        guard: &SpeechGuard,
        terms: &[kiku_core::materials::MeetingTerm],
        notify: Option<SpeakerNotify>,
    ) -> Result<CaptionEngine, String> {
        let settings = guard.settings.clone();
        self.sync_api_settings(&self.settings());
        self.ensure_runtime().await?;
        let speakers = self.speakers_for(&settings, notify).await;
        let model_id = guard.model.as_ref().map(|m| m.component_id.clone()).unwrap_or_default();
        let provider = self.provider_with_model(&settings, model_id).with_meeting_terms(terms.to_vec());
        match settings.caption_mode {
            CaptionMode::LocalCtc => {
                let model = guard.model.as_ref().ok_or_else(|| no_local_model(&settings.local_recognition_language))?;
                Ok(CaptionEngine::Local(self.local_pipeline(&settings, model, provider, speakers)?))
            }
            CaptionMode::LlmApi if asr_streaming(&settings) => Ok(CaptionEngine::Stream(self.stream_pipeline(provider, speakers)?)),
            CaptionMode::LlmApi => {
                let vad = self.vad_factory()?;
                Ok(CaptionEngine::Api(self.api_pipeline(&settings, provider, speakers, vad)))
            }
        }
    }

    /// Resolves and leases the models a meeting is about to use, until the guard is dropped.
    /// Local mode without an installed model for its language is refused.
    pub(crate) fn meeting_guard(&self, settings: &UserSettings) -> Result<SpeechGuard, String> {
        let catalog = self.coordinator.catalog();
        let model = match settings.caption_mode {
            CaptionMode::LocalCtc => Some(require_live_model(settings, catalog)?),
            CaptionMode::LlmApi => None,
        };
        self.guard(settings, model)
    }

    /// File transcription for the current mode: VAD plus the local model or the ASR API, and speakers
    /// when the setting is on and the speaker model is installed.
    pub(crate) async fn prepare_file_job(&self, language: &str, mode: Option<CaptionMode>) -> Result<FileJob, String> {
        let mut settings = self.settings();
        // The audio page names the mode the user picked for this file.
        if let Some(mode) = mode {
            settings.caption_mode = mode;
        }
        // The audio page picks the language per file; in local mode that picks the model too.
        if !kiku_core::is_auto_language(language) {
            settings.local_recognition_language = kiku_core::language_tag(language);
        }
        let language = if settings.caption_mode == CaptionMode::LlmApi && kiku_core::is_auto_language(language) {
            let resolved = settings.api_asr_language();
            if settings.asr_language_missing() {
                return Err("这种识别方式必须指定语言。请在「设置 → API 设置」的语音识别里选择语言。".into());
            }
            if resolved.is_empty() { "auto".into() } else { resolved }
        } else {
            kiku_core::effective_recognition_language(settings.caption_mode, language, &settings.local_recognition_language)
        };
        let model = match settings.caption_mode {
            CaptionMode::LocalCtc => {
                let local = &settings.local_recognition_language;
                Some(file_model(local, settings.local_model_choice(local), self.coordinator.catalog()).ok_or_else(|| no_local_model(local))?)
            }
            CaptionMode::LlmApi => None,
        };
        self.sync_api_settings(&self.settings());
        self.ensure_runtime().await?;
        let model_id = model.as_ref().map(|m| m.component_id.clone()).unwrap_or_default();
        let guard = self.guard(&settings, model)?;
        let vad = self.vad_factory()?;
        let speakers = self.speakers_for(&settings, None).await;
        let provider = self.provider_with_model(&settings, model_id);
        let backend = match settings.caption_mode {
            CaptionMode::LocalCtc => {
                let options = provider.for_language(&language);
                let loader = self.loader.clone();
                let transcriber = tokio::task::spawn_blocking(move || loader(&options))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.message)?;
                FileBackend::Local(transcriber)
            }
            CaptionMode::LlmApi => {
                let transcriber: Arc<dyn SegmentTranscriber> =
                    Arc::new(ApiSegmentTranscriber::new(self.asr_segments.clone(), self.feature_keys(Feature::Asr)));
                FileBackend::Api {
                    transcriber,
                    context: provider.transcribe_context(&language),
                    concurrency: asr_concurrency(&settings),
                }
            }
        };
        Ok(FileJob { vad, backend, speakers, _guard: guard })
    }

    /// Warms the local model when it is installed and nothing else is using it.
    /// Switching away from local mode, or having no model left, drops the warm copy.
    pub(crate) fn schedule_prewarm(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
        let settings = self.settings();
        let model = if settings.caption_mode == CaptionMode::LocalCtc { self.local_model(&settings) } else { None };
        let Some(model) = model else {
            let prewarmer = self.prewarmer.clone();
            handle.spawn(async move { prewarmer.clear().await });
            return;
        };
        if self.inflight.load(Ordering::SeqCst) > 0 || !self.runtime_present() {
            return;
        }
        let language = kiku_core::effective_recognition_language(
            settings.caption_mode,
            &settings.api_asr_language(),
            &settings.local_recognition_language,
        );
        let options = self.provider_with_model(&settings, model.component_id).for_language(&language);
        let prewarmer = self.prewarmer.clone();
        handle.spawn(async move {
            if let Err(e) = prewarmer.prewarm(&options).await {
                tracing::warn!(code = %e.code, "local speech model prewarm failed");
            }
        });
    }

    /// Drops the warm copy of a model that was uninstalled or replaced, then warms the next.
    pub(crate) fn models_changed(&self) {
        if self.inflight.load(Ordering::SeqCst) > 0 {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let prewarmer = self.prewarmer.clone();
                handle.spawn(async move { prewarmer.clear().await });
            }
            return;
        }
        self.schedule_prewarm();
    }

    fn guard(&self, settings: &UserSettings, model: Option<ModelCatalogEntry>) -> Result<SpeechGuard, String> {
        let leases = lease_models(&self.usage, self.coordinator.catalog(), model.as_ref(), settings.speaker_labels)?;
        Ok(SpeechGuard { _leases: leases, _inflight: InFlight::acquire(&self.inflight), settings: settings.clone(), model })
    }

    /// A meeting or a file transcription holds a lease on this model.
    pub(crate) fn model_in_use(&self, id: &str) -> bool {
        self.usage.is_in_use(id)
    }

    /// The local model live captions run: the user's choice for the local language, or another
    /// installed model of that language while the chosen one is not installed.
    pub(crate) fn local_model(&self, settings: &UserSettings) -> Option<ModelCatalogEntry> {
        live_model(settings, self.coordinator.catalog())
    }

    /// The model the environment check looks at: the one that runs, else the one to download.
    /// Empty when no supported language is selected.
    pub(crate) fn probed_local_model_id(&self, settings: &UserSettings) -> String {
        let language = &settings.local_recognition_language;
        self.local_model(settings)
            .or_else(|| ModelCatalog::chosen_local_model(language, settings.local_model_choice(language)))
            .map(|m| m.component_id)
            .unwrap_or_default()
    }

    pub(crate) fn provider_for(&self, settings: &UserSettings) -> SpeechOptionsProvider {
        self.provider_with_model(settings, self.local_model(settings).map(|m| m.component_id).unwrap_or_default())
    }

    fn provider_with_model(&self, settings: &UserSettings, local_model: String) -> SpeechOptionsProvider {
        let hotwords = ModelCatalog::find(&local_model).and_then(|m| m.model_type).is_none_or(|t| t.supports_hotwords());
        SpeechOptionsProvider::new(SpeechOptions {
            mode: settings.caption_mode,
            language: if settings.caption_mode == CaptionMode::LlmApi {
                settings.api_asr_language()
            } else {
                settings.local_recognition_language.clone()
            },
            local_model,
            model_dir: Some(self.model_directory.clone()),
            num_threads: self.num_threads.max(1) as usize,
            initial_prompt: None,
            hotwords: Vec::new(),
        })
        .with_dictionaries(self.dictionaries.clone())
        .with_hotword_decoding(hotwords)
    }

    /// A streaming model shows the text while it is spoken, so long speech is not cut into
    /// pieces (a cut would restart the stream with no left context). With "长句自动断句" on, it
    /// instead commits its text at short pauses while the stream runs (`kiku_speech::pause`);
    /// sentence ends are committed either way. Offline (segment) models are cut by the splitter.
    /// The pipeline itself picks the segment or streaming worker by the loaded model.
    fn local_pipeline(
        &self,
        settings: &UserSettings,
        model: &ModelCatalogEntry,
        provider: SpeechOptionsProvider,
        speakers: Option<SpeakerConfig>,
    ) -> Result<LocalVadPipeline, String> {
        let streaming = model.is_streaming();
        let chosen = settings.local_model_choice(&settings.local_recognition_language).unwrap_or("");
        tracing::info!(model = %model.component_id, chosen, streaming, "local caption model");
        let split = if streaming { Arc::new(AtomicBool::new(false)) } else { self.split_enabled.clone() };
        let vad = self.vad_factory_with(split)?;
        let mut pipeline = LocalVadPipeline::from_prewarmer(self.prewarmer.clone(), vad, provider).with_options(LocalVadOptions {
            partial_interval: self.partial_interval,
            ..LocalVadOptions::default()
        });
        if streaming {
            pipeline = pipeline.with_pauses(PauseCommits {
                detector: self.pause_vad_factory()?,
                options: PauseOptions::default(),
                enabled: self.split_enabled.clone(),
            });
        }
        if let Some(speakers) = speakers {
            pipeline = pipeline.with_speakers(speakers);
        }
        Ok(pipeline)
    }

    fn api_pipeline(
        &self,
        settings: &UserSettings,
        provider: SpeechOptionsProvider,
        speakers: Option<SpeakerConfig>,
        vad: VadFactory,
    ) -> SegmentedApiPipeline {
        let transcriber: Arc<dyn SegmentTranscriber> =
            Arc::new(ApiSegmentTranscriber::new(self.asr_segments.clone(), self.feature_keys(Feature::Asr)));
        let mut pipeline = SegmentedApiPipeline::new(transcriber, vad, provider).with_options(ApiPipelineOptions {
            max_concurrency: asr_concurrency(settings),
            stop_timeout: Duration::from_secs(15),
        });
        if let Some(speakers) = speakers {
            pipeline = pipeline.with_speakers(speakers);
        }
        pipeline
    }

    /// Streaming recognition over the provider's realtime WebSocket. Sentences are cut from the
    /// streamed text, so the VAD here only gates audio and marks pauses: it is never split
    /// ("长句自动断句" does not apply).
    fn stream_pipeline(&self, provider: SpeechOptionsProvider, speakers: Option<SpeakerConfig>) -> Result<StreamingApiPipeline, String> {
        let name = onnx_name(SILERO_VAD)?;
        let path = self.installed_named(SILERO_VAD, &name).ok_or_else(|| "VAD 模型未安装（环境页可下载）。".to_string())?;
        let vad = make_vad_factory(self.sherpa.clone(), path, self.vad, Arc::new(AtomicBool::new(false)));
        let recognizer = Arc::new(RealtimeAsr::new(self.asr.clone(), self.feature_keys(Feature::Asr)));
        let mut pipeline = StreamingApiPipeline::new(recognizer, vad, provider);
        if let Some(speakers) = speakers {
            pipeline = pipeline.with_speakers(speakers);
        }
        Ok(pipeline)
    }

    fn vad_factory(&self) -> Result<VadFactory, String> {
        self.vad_factory_with(self.split_enabled.clone())
    }

    /// The pause detector for streaming models: a second Silero with the settings in
    /// `kiku_speech::PAUSE_VAD`.
    fn pause_vad_factory(&self) -> Result<VadFactory, String> {
        let name = onnx_name(SILERO_VAD)?;
        let model = self.installed_named(SILERO_VAD, &name).ok_or_else(|| "VAD 模型未安装（环境页可下载）。".to_string())?;
        let sherpa = self.sherpa.clone();
        Ok(Arc::new(move || {
            let rt = sherpa.get()?;
            let p = kiku_speech::PAUSE_VAD;
            let detector = SileroVad::new(
                &rt,
                &VadConfig {
                    model: model.clone(),
                    threshold: p.threshold,
                    min_silence_ms: p.min_silence_ms,
                    min_speech_ms: p.min_speech_ms,
                    max_speech_seconds: p.max_speech_seconds,
                    num_threads: 1,
                },
            )?;
            Ok(Box::new(detector) as Box<dyn VoiceActivityDetector>)
        }))
    }

    fn vad_factory_with(&self, split: Arc<AtomicBool>) -> Result<VadFactory, String> {
        let name = onnx_name(SILERO_VAD)?;
        let path = self.installed_named(SILERO_VAD, &name).ok_or_else(|| "VAD 模型未安装（环境页可下载）。".to_string())?;
        Ok(make_vad_factory(self.sherpa.clone(), path, self.vad, split))
    }

    /// Speaker labels when the setting is on and the model is on disk. A load failure is logged
    /// and captions continue without labels (preflight already warned).
    async fn speakers_for(&self, settings: &UserSettings, notify: Option<SpeakerNotify>) -> Option<SpeakerConfig> {
        if !settings.speaker_labels {
            return None;
        }
        let Ok(name) = onnx_name(SPEAKER_CAMPPLUS) else { return None };
        let Some(path) = self.installed_named(SPEAKER_CAMPPLUS, &name) else {
            tracing::info!("speaker labels skipped: model not installed");
            return None;
        };
        let sherpa = self.sherpa.clone();
        // One utterance at a time, off the audio loop: one thread keeps up and leaves the cores
        // to the recognizer.
        let threads = kiku_speech::SPEAKER_THREADS;
        let threshold = self.speaker_threshold;
        let max_speakers = self.max_speakers;
        match tokio::task::spawn_blocking(move || load_speaker(&sherpa, path, threads, threshold, max_speakers)).await {
            Ok(Ok(mut config)) => {
                config.notify = notify;
                Some(config)
            }
            Ok(Err(e)) => {
                tracing::warn!(code = %e.code, error = %e, "speaker model failed to load");
                None
            }
            Err(e) => {
                tracing::warn!(error = %e, "speaker model task failed");
                None
            }
        }
    }

    fn installed_named(&self, id: &str, name: &str) -> Option<PathBuf> {
        let entry = ModelCatalog::find(id)?;
        self.coordinator.catalog().installed_file(&entry, name)
    }
}

/// Whether a feature can run: address and model ([`FeatureStatus::config_ok`]) and key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FeatureStatus {
    pub config_ok: bool,
    pub key_ok: bool,
}

impl FeatureStatus {
    pub fn ready(self) -> bool {
        self.config_ok && self.key_ok
    }
}

pub(crate) fn resolve(settings: &UserSettings, feature: Feature) -> Option<ResolvedFeature> {
    resolve_feature(&settings.api_providers, &settings.primary_provider_id, &settings.api_features, feature)
}

/// The live settings of `feature` from the saved choices and the provider's DPAPI address.
pub(crate) fn live_feature_settings(settings: &UserSettings, secrets: &SecretStore, feature: Feature) -> ApiSettings {
    match resolve(settings, feature) {
        Some(resolved) => {
            let base = secrets.read_provider_url(&resolved.provider.id).ok().flatten().unwrap_or_default();
            kiku_ai::settings_for(&resolved, &base)
        }
        None => ApiSettings { config_error: Some("未配置 API 服务商（设置 → API 设置）。".into()), ..ApiSettings::default() },
    }
}

/// The saved speech-recognition choice uses a streaming protocol (captions only).
pub(crate) fn asr_streaming(settings: &UserSettings) -> bool {
    resolve(settings, Feature::Asr).is_some_and(|r| r.asr_protocol.is_streaming())
}

/// Segmented recognition with the same provider: the chosen protocol, or the preset's segmented
/// protocol and model when the choice is streaming.
pub(crate) fn segmented_asr_settings(settings: &UserSettings, secrets: &SecretStore) -> ApiSettings {
    match resolve(settings, Feature::Asr) {
        Some(resolved) => {
            let base = secrets.read_provider_url(&resolved.provider.id).ok().flatten().unwrap_or_default();
            kiku_ai::settings_for(&resolved.segmented_asr(), &base)
        }
        None => live_feature_settings(settings, secrets, Feature::Asr),
    }
}

/// The translation queue's own fields: the user toggle (or the admin default), the target (the UI
/// language), and source/concurrency from appsettings.json.
fn apply_translation_settings(api: &mut ApiSettings, s: &UserSettings, enabled_by_config: bool, defaults: &(usize, String)) {
    api.enabled = s.translation_enabled || enabled_by_config;
    api.target_language = kiku_core::ui_target_language(&s.ui_language).into();
    api.max_concurrency = defaults.0;
    api.source_language = defaults.1.clone();
}

fn asr_concurrency(settings: &UserSettings) -> usize {
    resolve(settings, Feature::Asr).map_or(2, |r| r.max_concurrency.max(1) as usize)
}

/// The API key of the provider a feature currently uses.
struct FeatureKeys {
    feature: Feature,
    settings: Arc<Mutex<UserSettings>>,
    secrets: Arc<SecretStore>,
}

impl KeySource for FeatureKeys {
    fn api_key(&self) -> Result<String, String> {
        let provider = {
            let settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            resolve(&settings, self.feature).map(|r| r.provider)
        };
        let provider = provider.ok_or_else(|| "未配置 API 服务商。".to_string())?;
        if !self.secrets.has_provider_key(&provider.id) {
            return Err(format!("服务商「{}」未配置 API Key。", provider.display_name()));
        }
        self.secrets
            .read_provider_key(&provider.id)
            .map_err(|_| format!("读取服务商「{}」的 API Key 失败（密文可能损坏）。", provider.display_name()))
    }
}

/// The local model live captions run for the settings' local recognition language: the user's
/// choice when installed, else another installed model of that language, else none. The stored
/// choice is never changed here.
pub(crate) fn live_model(settings: &UserSettings, catalog: &ModelCatalog) -> Option<ModelCatalogEntry> {
    let language = &settings.local_recognition_language;
    ModelCatalog::resolve_local_model(language, settings.local_model_choice(language), |e| catalog.is_installed(e))
}

/// [`live_model`], or the reason local captions cannot start. Nothing here falls back to the API.
pub(crate) fn require_live_model(settings: &UserSettings, catalog: &ModelCatalog) -> Result<ModelCatalogEntry, String> {
    live_model(settings, catalog).ok_or_else(|| no_local_model(&settings.local_recognition_language))
}

/// Why local captions cannot run for `language`.
pub(crate) fn no_local_model(language: &str) -> String {
    if language.trim().is_empty() {
        "还没有选择识别语言。请先选择一种语言。".into()
    } else if kiku_core::local_language(language).is_none() {
        format!("不支持识别语言「{}」。请重新选择一种语言。", language.trim())
    } else {
        MODEL_MISSING.into()
    }
}

const MODEL_MISSING: &str = "所选语言没有已下载的本地识别模型。请下载模型，或改选其他语言。";

/// The local model file transcription runs. Files are not live, so an offline model is preferred:
/// the chosen one when it is a standard offline model, else the first installed standard offline
/// model, else whatever is installed (TinyASR or a streaming model).
pub(crate) fn file_model(language: &str, chosen: Option<&str>, catalog: &ModelCatalog) -> Option<ModelCatalogEntry> {
    let standard = |e: &ModelCatalogEntry| !e.is_streaming() && !e.is_tinyasr() && catalog.is_installed(e);
    ModelCatalog::selected_local_model(language, chosen)
        .filter(standard)
        .or_else(|| ModelCatalog::local_models_for(language).into_iter().find(standard))
        .or_else(|| ModelCatalog::resolve_local_model(language, chosen, |e| catalog.is_installed(e)))
}

/// Leases the VAD, the local model and the speaker model a session uses. A local model removed
/// between choosing and leasing it is refused.
fn lease_models(
    usage: &Arc<ModelUsageRegistry>,
    catalog: &ModelCatalog,
    model: Option<&ModelCatalogEntry>,
    speakers: bool,
) -> Result<Vec<ModelLease>, String> {
    let mut leases = vec![usage.acquire(SILERO_VAD)];
    if let Some(model) = model {
        leases.push(usage.acquire(&model.component_id));
        if !catalog.is_installed(model) {
            return Err(MODEL_MISSING.into());
        }
    }
    if speakers {
        leases.push(usage.acquire(SPEAKER_CAMPPLUS));
    }
    Ok(leases)
}

fn onnx_name(id: &str) -> Result<String, String> {
    let entry = ModelCatalog::find(id).ok_or_else(|| format!("未知组件：{id}"))?;
    entry
        .files
        .iter()
        .find(|f| f.name.ends_with(".onnx"))
        .map(|f| f.name.clone())
        .ok_or_else(|| format!("{id} 没有模型文件。"))
}

/// Loads the local recognizer of `opts.local_model` (see `kiku_ctc::build_local_recognizer`):
/// with dictionary hotwords it decodes with CTC prefix beam search or modified beam search.
fn local_loader(sherpa: Arc<SherpaSlot>, fallback_dir: PathBuf) -> TranscriberLoader {
    Arc::new(move |opts: &SpeechOptions| {
        let rt = sherpa.get()?;
        let dir = opts.model_dir.clone().unwrap_or_else(|| fallback_dir.clone());
        let catalog = ModelCatalog::new(Some(dir));
        let entry = ModelCatalog::find(&opts.local_model)
            .ok_or_else(|| SpeechError::new("model_not_found", format!("未知的本地识别模型：{}", opts.local_model)))?;
        if catalog.installed_files(&entry).is_none() {
            return Err(SpeechError::new("model_not_found", "本地识别模型未安装（环境页可下载）。"));
        }
        if !kiku_core::local_language(&opts.language).is_some_and(|l| ModelCatalog::languages_of(&entry).contains(&l)) {
            return Err(SpeechError::new("unsupported_language", format!("{} 不支持识别语言：{}", entry.component_id, opts.language)));
        }
        let model_type = entry
            .model_type
            .ok_or_else(|| SpeechError::new("model_not_found", format!("{} 不是识别模型。", entry.component_id)))?;
        let file = |name: &str| catalog.installed_file(&entry, name).ok_or_else(|| SpeechError::new("model_not_found", format!("本地识别模型缺少 {name}。")));
        let local = kiku_ctc::build_local_recognizer(
            &rt,
            &kiku_sherpa::LocalModelSpec {
                model_type,
                file: &file,
                bpe_vocab: entry.file("bpe.vocab").map(|_| file("bpe.vocab")).transpose()?,
                num_threads: opts.num_threads,
                language: &opts.language,
                hotwords: (model_type.supports_hotwords() && opts.local_hotwords()).then_some(opts.hotwords.as_slice()),
                hotword_score: None,
            },
        )?;
        tracing::info!(model = %entry.component_id, decoder = ?local.decoder, terms = opts.hotwords.len(), sequences = local.sequences, "local recognizer loaded");
        Ok(local.transcriber)
    })
}

/// Silero segments, with long speech cut into caption-sized pieces (see `kiku_speech::split`)
/// while `split` is on. The flag is read live, so a running meeting follows the setting.
fn make_vad_factory(sherpa: Arc<SherpaSlot>, model: PathBuf, vad: VadParams, split: Arc<AtomicBool>) -> VadFactory {
    let silero: VadFactory = Arc::new(move || {
        let rt = sherpa.get()?;
        let detector = SileroVad::new(
            &rt,
            &VadConfig {
                model: model.clone(),
                threshold: vad.threshold,
                min_silence_ms: vad.min_silence_ms,
                min_speech_ms: vad.min_speech_ms,
                max_speech_seconds: vad.max_speech_seconds,
                num_threads: 1,
            },
        )?;
        Ok(Box::new(detector) as Box<dyn VoiceActivityDetector>)
    });
    kiku_speech::split_long_speech_switchable(silero, kiku_speech::SplitOptions::default(), split)
}

fn load_speaker(sherpa: &SherpaSlot, model: PathBuf, threads: i32, threshold: f32, max_speakers: usize) -> Result<SpeakerConfig, SpeechError> {
    let rt = sherpa.get()?;
    let embedder = SherpaSpeaker::new(&rt, &SpeakerEmbedderConfig { model, num_threads: threads.max(1) })?;
    let mut config = SpeakerConfig::new(Arc::new(embedder) as Arc<dyn SpeakerEmbedder>);
    config.threshold = threshold;
    config.max_speakers = max_speakers.max(1);
    Ok(config)
}

impl AppState {
    /// Finishes meetings a crash left open (rows, exports), recovers interrupted translation jobs
    /// and purges quarantined deletes. Runs once at startup.
    pub fn recover_on_startup(&self) {
        let message = match kiku_storage::recover(&self.store, &self.exporter) {
            Ok(r) if r.recovered == 0 && r.failed == 0 => String::new(),
            Ok(r) if r.failed == 0 => format!("启动恢复：已恢复 {} 个会话。", r.recovered),
            Ok(r) => format!("启动恢复：已恢复 {} 个会话，{} 个失败（详见日志）。", r.recovered, r.failed),
            Err(e) => {
                tracing::error!(error = %e, "startup recovery failed");
                format!("启动恢复失败（数据库可能损坏）：{e}")
            }
        };
        kiku_storage::purge_quarantine(&self.storage_options);
        *self.recovery.lock().unwrap_or_else(|p| p.into_inner()) = message;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiku_components::{NEMOTRON_EN, NEMOTRON_JA, PARAKEET_EN, PARAKEET_JA, XASR_ZH, XASR_ZH_STREAMING};
    use kiku_config::api::{ApiProvider, FeatureSettings, PRESET_BAILIAN, PRESET_CUSTOM, PRESET_OPENAI};

    /// Puts every file of an entry on disk (non-empty), as the catalog's presence check wants.
    fn install(dir: &Path, id: &str) {
        let entry = ModelCatalog::find(id).unwrap();
        for f in &entry.files {
            let path = dir.join(&entry.install_dir).join(&f.name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
    }

    #[test]
    fn live_captions_run_the_chosen_model_and_files_prefer_the_offline_one() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = ModelCatalog::new(Some(dir.path().to_path_buf()));
        let live = |s: &UserSettings| live_model(s, &catalog).map(|e| e.component_id).unwrap_or_default();
        let file = |l: &str| file_model(l, None, &catalog).map(|e| e.component_id).unwrap_or_default();
        let mut s = UserSettings { local_recognition_language: "ja".into(), ..UserSettings::default() };
        // Nothing installed: no model.
        assert!(live_model(&s, &catalog).is_none() && file_model("ja", None, &catalog).is_none());
        // Only the streaming model installed: both fall back to it, the choice is unchanged.
        install(dir.path(), NEMOTRON_JA);
        assert_eq!(live(&s), NEMOTRON_JA);
        assert!(live_model(&s, &catalog).unwrap().is_streaming());
        assert_eq!(file("ja"), NEMOTRON_JA);
        assert!(s.local_models.is_empty());
        // Both installed: live follows the choice; files keep the offline model.
        install(dir.path(), PARAKEET_JA);
        assert_eq!(live(&s), PARAKEET_JA);
        s.local_models.insert("ja".into(), NEMOTRON_JA.into());
        assert_eq!(live(&s), NEMOTRON_JA);
        assert_eq!(file_model("ja", Some(NEMOTRON_JA), &catalog).unwrap().component_id, PARAKEET_JA);
        // Choices are per language; a choice of another language's model is ignored.
        s.local_recognition_language = "en".into();
        install(dir.path(), PARAKEET_EN);
        install(dir.path(), NEMOTRON_EN);
        assert_eq!(live(&s), PARAKEET_EN);
        s.local_models.insert("en".into(), PARAKEET_JA.into());
        assert_eq!(live(&s), PARAKEET_EN);
        s.local_recognition_language = "zh".into();
        s.local_models.insert("zh".into(), XASR_ZH_STREAMING.into());
        install(dir.path(), XASR_ZH);
        assert_eq!(live(&s), XASR_ZH, "the chosen streaming model is missing");
        assert_eq!(file("zh-CN"), XASR_ZH);
        // A chosen offline model also transcribes files.
        install(dir.path(), kiku_components::WHISPER_TURBO);
        assert_eq!(file_model("zh", Some(kiku_components::WHISPER_TURBO), &catalog).unwrap().component_id, kiku_components::WHISPER_TURBO);
        assert_eq!(file("th"), kiku_components::WHISPER_TURBO);
    }

    #[test]
    fn local_captions_without_a_model_are_refused_with_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = ModelCatalog::new(Some(dir.path().to_path_buf()));
        install(dir.path(), PARAKEET_JA);
        let refusal = |l: &str| {
            let s = UserSettings { local_recognition_language: l.into(), caption_mode: CaptionMode::LocalCtc, ..UserSettings::default() };
            require_live_model(&s, &catalog).unwrap_err()
        };
        assert!(refusal("").contains("还没有选择"));
        assert!(refusal("auto").contains("不支持") && refusal("sw").contains("sw"));
        assert!(refusal("ko").contains("没有已下载的本地识别模型"), "the installed Japanese model is not borrowed");
    }

    #[test]
    fn every_model_family_is_resolved_and_leased() {
        for entry in ModelCatalog::entries_of(kiku_components::ComponentKind::LocalAsrModel) {
            let dir = tempfile::tempdir().unwrap();
            let catalog = ModelCatalog::new(Some(dir.path().to_path_buf()));
            install(dir.path(), &entry.component_id);
            for language in ModelCatalog::languages_of(&entry) {
                let mut s = UserSettings { local_recognition_language: language.into(), ..UserSettings::default() };
                s.local_models.insert(language.into(), entry.component_id.clone());
                let model = require_live_model(&s, &catalog).unwrap();
                assert_eq!(model.component_id, entry.component_id, "{language}");
                assert_eq!(file_model(language, Some(&entry.component_id), &catalog).unwrap().component_id, entry.component_id);
                let usage = Arc::new(ModelUsageRegistry::new());
                let leases = lease_models(&usage, &catalog, Some(&model), false).unwrap();
                assert!(usage.is_in_use(&entry.component_id) && usage.is_in_use(SILERO_VAD));
                drop(leases);
                assert!(!usage.is_in_use(&entry.component_id));
            }
            std::fs::remove_dir_all(dir.path().join(&entry.install_dir)).unwrap();
            let usage = Arc::new(ModelUsageRegistry::new());
            assert!(lease_models(&usage, &catalog, Some(&entry), false).is_err(), "removed before it was leased");
            assert!(!usage.is_in_use(&entry.component_id) && !usage.is_in_use(SILERO_VAD));
        }
    }

    fn settings_with_providers() -> UserSettings {
        let mut s = UserSettings {
            api_providers: vec![
                ApiProvider { id: "oa".into(), preset: PRESET_OPENAI.into(), ..ApiProvider::default() },
                ApiProvider { id: "gw".into(), preset: PRESET_CUSTOM.into(), ..ApiProvider::default() },
            ],
            primary_provider_id: "oa".into(),
            ..UserSettings::default()
        };
        s.api_features.translation.model = "gpt-5.4-mini".into();
        s.api_features.asr = FeatureSettings { provider_id: "gw".into(), max_concurrency: 4, protocol: "openai-transcriptions".into(), ..FeatureSettings::default() };
        s
    }

    #[cfg(windows)]
    #[test]
    fn features_read_their_provider_address_and_key() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(SecretStore::new(dir.path()).unwrap());
        secrets.save_provider_url("oa", "https://api.openai.com/v1").unwrap();
        secrets.save_provider_url("gw", "https://gw.example/v1").unwrap();
        secrets.save_provider_key("gw", "gw-key").unwrap();
        let s = settings_with_providers();

        let tr = live_feature_settings(&s, &secrets, Feature::Translation);
        assert_eq!((tr.endpoint.as_str(), tr.model.as_str()), ("https://api.openai.com/v1/chat/completions", "gpt-5.4-mini"));
        let asr = live_feature_settings(&s, &secrets, Feature::Asr);
        assert_eq!(asr.endpoint, "https://gw.example/v1/audio/transcriptions");
        assert_eq!(asr_concurrency(&s), 4);

        let shared = Arc::new(Mutex::new(s.clone()));
        let asr_keys = FeatureKeys { feature: Feature::Asr, settings: shared.clone(), secrets: secrets.clone() };
        assert_eq!(asr_keys.api_key().unwrap(), "gw-key");
        let tr_keys = FeatureKeys { feature: Feature::Translation, settings: shared.clone(), secrets: secrets.clone() };
        assert!(tr_keys.api_key().unwrap_err().contains("未配置"));
        // Moving translation to the gateway provider applies to the next request.
        shared.lock().unwrap().api_features.translation.provider_id = "gw".into();
        assert_eq!(tr_keys.api_key().unwrap(), "gw-key");
    }

    #[cfg(windows)]
    #[test]
    fn streaming_captions_keep_segmented_recognition_for_files() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = SecretStore::new(dir.path()).unwrap();
        secrets.save_provider_url("bl", "https://dashscope.aliyuncs.com/compatible-mode/v1").unwrap();
        let mut s = UserSettings {
            api_providers: vec![ApiProvider { id: "bl".into(), preset: PRESET_BAILIAN.into(), region: "cn".into(), ..ApiProvider::default() }],
            primary_provider_id: "bl".into(),
            ..UserSettings::default()
        };
        s.api_features.asr = FeatureSettings {
            protocol: "qwen-asr-realtime".into(),
            model: "qwen3-asr-flash-realtime".into(),
            ..FeatureSettings::default()
        };
        assert!(asr_streaming(&s));
        let live = live_feature_settings(&s, &secrets, Feature::Asr);
        assert!(live.endpoint.starts_with("wss://"), "{}", live.endpoint);
        assert!(live.endpoint.ends_with("model=qwen3-asr-flash-realtime"), "{}", live.endpoint);
        let files = segmented_asr_settings(&s, &secrets);
        assert!(files.endpoint.starts_with("https://"), "{}", files.endpoint);
        assert_eq!(files.model, "qwen3-asr-flash");

        s.api_features.asr.protocol = "qwen-asr".into();
        s.api_features.asr.model = "qwen3-asr-flash".into();
        assert!(!asr_streaming(&s));
        assert_eq!(segmented_asr_settings(&s, &secrets).endpoint, live_feature_settings(&s, &secrets, Feature::Asr).endpoint);
    }

    #[test]
    fn no_provider_means_a_clear_config_error() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = SecretStore::new(dir.path()).unwrap();
        let live = live_feature_settings(&UserSettings::default(), &secrets, Feature::Asr);
        assert!(live.config_error.unwrap().contains("API 设置"));
        assert_eq!(asr_concurrency(&UserSettings::default()), 2);
    }

    #[test]
    fn translation_fields_follow_the_ui_and_admin_defaults() {
        let mut api = ApiSettings::default();
        let s = UserSettings { translation_enabled: false, ui_language: "en-US".into(), ..UserSettings::default() };
        apply_translation_settings(&mut api, &s, false, &(3, "ja".into()));
        assert!(!api.enabled);
        assert_eq!((api.target_language.as_str(), api.source_language.as_str(), api.max_concurrency), ("en", "ja", 3));
        apply_translation_settings(&mut api, &s, true, &(3, "ja".into()));
        assert!(api.enabled, "appsettings.json can force translation on");
    }
}
