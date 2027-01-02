//! On-device translator: same [`Translator`] interface as the cloud client. Inference runs on
//! the M2M100 worker thread; glossary terms are applied as post-replacement.

use crate::chat::ApiError;
use crate::translation::{TranslationRequest, Translator};
use async_trait::async_trait;
use kiku_core::TranslationErrorCode;
use kiku_mt::{apply_glossary, FirefoxWorker, MtError, TranslateStats, TranslateWorker};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Lazily starts the local worker the first time a caption is translated on-device. Two engines
/// live here: M2M100 (ONNX Runtime) and the Firefox models; only the one the settings choose is
/// started, and [`Self::unload`] drops both so a model can be uninstalled or switched.
pub struct LocalEngine {
    onnxruntime: PathBuf,
    model_dir: PathBuf,
    firefox_dir: Option<PathBuf>,
    worker: Mutex<Option<Arc<TranslateWorker>>>,
    firefox: Mutex<Option<Arc<FirefoxWorker>>>,
}

impl LocalEngine {
    pub fn new(onnxruntime: PathBuf, model_dir: PathBuf) -> Self {
        Self { onnxruntime, model_dir, firefox_dir: None, worker: Mutex::new(None), firefox: Mutex::new(None) }
    }

    /// Adds the Firefox translation models folder (the `firefox-translations` catalog entry).
    pub fn with_firefox(mut self, dir: PathBuf) -> Self {
        self.firefox_dir = Some(dir);
        self
    }

    pub fn model_dir(&self) -> &std::path::Path {
        &self.model_dir
    }

    /// Drops the workers (their threads end and the model files are closed once in-flight
    /// translations finish), so a model can be uninstalled or the other engine chosen. The next
    /// caption starts the chosen engine again.
    pub fn unload(&self) {
        self.unload_model(kiku_mt::LOCAL_MODEL_ID);
        self.unload_model(kiku_mt::FIREFOX_MODEL_ID);
    }

    /// Drops only the worker of `model_id`, leaving the other engine loaded.
    pub fn unload_model(&self, model_id: &str) {
        if model_id.eq_ignore_ascii_case(kiku_mt::FIREFOX_MODEL_ID) {
            self.firefox.lock().unwrap_or_else(|e| e.into_inner()).take();
        } else {
            self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }

    fn worker(&self) -> Result<Arc<TranslateWorker>, ApiError> {
        let mut slot = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            let started = TranslateWorker::start(&self.onnxruntime, self.model_dir.clone()).map_err(map_mt)?;
            *slot = Some(Arc::new(started));
        }
        Ok(Arc::clone(slot.as_ref().unwrap()))
    }

    fn firefox_worker(&self) -> Result<Arc<FirefoxWorker>, ApiError> {
        let dir = self.firefox_dir.clone().ok_or_else(|| ApiError::new(TranslationErrorCode::InvalidConfig, "Firefox 本地翻译模型目录未配置。".to_string()))?;
        let mut slot = self.firefox.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            let started = FirefoxWorker::start(dir).map_err(map_mt)?;
            *slot = Some(Arc::new(started));
        }
        Ok(Arc::clone(slot.as_ref().unwrap()))
    }

    /// Translates with the local model `model_id` (`m2m100-418m` or `firefox-translations`).
    fn translate_with(&self, model_id: &str, text: &str, src: &str, tgt: &str, wait: bool) -> Result<TranslateStats, MtError> {
        if model_id.eq_ignore_ascii_case(kiku_mt::FIREFOX_MODEL_ID) {
            let worker = self.firefox_worker().map_err(mt_from_api)?;
            if wait {
                worker.translate_wait(text, src, tgt)
            } else {
                worker.translate(text, src, tgt)
            }
        } else {
            let worker = self.worker().map_err(mt_from_api)?;
            if wait {
                worker.translate_wait(text, src, tgt)
            } else {
                worker.translate(text, src, tgt)
            }
        }
    }
}

/// Keeps the original error text when a worker start failed after mapping it to an [`ApiError`].
fn mt_from_api(e: ApiError) -> MtError {
    MtError::Runtime(e.message)
}

pub struct LocalTranslator {
    engine: Arc<LocalEngine>,
    wait: bool,
    /// The local model the settings currently choose (`m2m100-418m` by default).
    model: Arc<dyn Fn() -> String + Send + Sync>,
}

impl LocalTranslator {
    pub fn new(engine: Arc<LocalEngine>) -> Self {
        Self { engine, wait: false, model: Arc::new(|| kiku_mt::LOCAL_MODEL_ID.to_string()) }
    }

    /// Reads the chosen local model id at translation time, so a change applies to the next one.
    pub fn with_model(engine: Arc<LocalEngine>, model: Arc<dyn Fn() -> String + Send + Sync>) -> Self {
        Self { engine, wait: false, model }
    }

    /// Translates with `model_id` and waits for a free worker slot instead of dropping: the
    /// settings test and CLI measurements. The caller names the model, so a test never runs a
    /// different one than the user chose.
    pub fn waiting(engine: Arc<LocalEngine>, model_id: &str) -> Self {
        let model_id = model_id.to_string();
        Self { engine, wait: true, model: Arc::new(move || model_id.clone()) }
    }
}

/// Picks the local engine or the cloud client from the current settings, so the caption
/// pipeline keeps talking to one [`Translator`].
pub struct RoutingTranslator {
    api: Arc<dyn Translator>,
    local: LocalTranslator,
    use_local: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl RoutingTranslator {
    pub fn new(api: Arc<dyn Translator>, local: LocalTranslator, use_local: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        Self { api, local, use_local }
    }
}

#[async_trait]
impl Translator for LocalTranslator {
    async fn translate(&self, req: &TranslationRequest) -> Result<String, ApiError> {
        if req.text.trim().is_empty() {
            return Err(ApiError::new(TranslationErrorCode::InvalidResponse, "空文本不翻译。"));
        }
        let src = local_source(&req.source_language, &req.text);
        if kiku_core::same_language(&src, &req.target_language) {
            return Ok(req.text.clone());
        }
        let engine = Arc::clone(&self.engine);
        let wait = self.wait;
        let model = (self.model)();
        let text = req.text.clone();
        let tgt = req.target_language.clone();
        let stats = tokio::task::spawn_blocking(move || engine.translate_with(&model, &text, &src, &tgt, wait))
        .await
        .map_err(|e| ApiError::new(TranslationErrorCode::Unknown, e.to_string()))?
        .map_err(map_mt)?;
        if stats.text.trim().is_empty() {
            return Err(ApiError::new(TranslationErrorCode::InvalidResponse, "翻译结果为空。"));
        }
        Ok(apply_glossary(&req.text, stats.text.trim(), &req.glossary.terms, &req.glossary.corrections))
    }
}

#[async_trait]
impl Translator for RoutingTranslator {
    async fn translate(&self, req: &TranslationRequest) -> Result<String, ApiError> {
        if (self.use_local)() {
            self.local.translate(req).await
        } else {
            self.api.translate(req).await
        }
    }
}

/// M2M100 needs a concrete source: in `auto` sessions it is read from the caption itself.
fn local_source(source: &str, text: &str) -> String {
    match kiku_core::language_tag(source).as_str() {
        "auto" | "und" => kiku_core::detect_language(text).map_or_else(|| source.to_string(), str::to_string),
        _ => source.to_string(),
    }
}

fn map_mt(e: MtError) -> ApiError {
    match e {
        MtError::Dropped => ApiError::new(TranslationErrorCode::ServiceUnavailable, e.to_string()),
        MtError::Language(_) | MtError::UnsupportedPair(_) | MtError::TraditionalChinese(_) | MtError::ModelMissing(_) | MtError::Load(_) | MtError::Runtime(_) => {
            ApiError::new(TranslationErrorCode::InvalidConfig, e.to_string())
        }
        MtError::Translate(_) => ApiError::new(TranslationErrorCode::Unknown, e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedApi(&'static str);

    #[async_trait]
    impl Translator for FixedApi {
        async fn translate(&self, req: &TranslationRequest) -> Result<String, ApiError> {
            Ok(format!("api:{}:{}", self.0, req.model))
        }
    }

    #[tokio::test]
    async fn an_api_choice_never_reaches_the_local_engine() {
        // The local engine points at folders that do not exist and its model closure names the
        // Firefox engine: an API user's request must neither consult the closure nor start or
        // load anything local, whatever the stored local model id is.
        let engine = Arc::new(
            LocalEngine::new(PathBuf::from("no-such-onnxruntime.dll"), PathBuf::from("no-such-m2m100"))
                .with_firefox(PathBuf::from("no-such-firefox")),
        );
        let local = LocalTranslator::with_model(engine, Arc::new(|| kiku_mt::FIREFOX_MODEL_ID.to_string()));
        let router = RoutingTranslator::new(Arc::new(FixedApi("cloud")), local, Arc::new(|| false));
        let req = TranslationRequest {
            text: "本日の会議を始めます。".into(),
            source_language: "ja".into(),
            target_language: "zh".into(),
            model: "gpt-cloud".into(),
            prompt_version: 2,
            glossary: Default::default(),
        };
        assert_eq!(router.translate(&req).await.unwrap(), "api:cloud:gpt-cloud");
    }

    #[tokio::test]
    async fn a_local_choice_still_uses_the_local_engine() {
        // Same impossible folders, but now the routing chooses local: the error proves the
        // request went to the local engine and not to the API.
        let engine = Arc::new(
            LocalEngine::new(PathBuf::from("no-such-onnxruntime.dll"), PathBuf::from("no-such-m2m100"))
                .with_firefox(PathBuf::from("no-such-firefox")),
        );
        let local = LocalTranslator::waiting(engine, kiku_mt::LOCAL_MODEL_ID);
        let router = RoutingTranslator::new(Arc::new(FixedApi("cloud")), local, Arc::new(|| true));
        let req = TranslationRequest {
            text: "本日の会議を始めます。".into(),
            source_language: "ja".into(),
            target_language: "zh".into(),
            model: "gpt-cloud".into(),
            prompt_version: 2,
            glossary: Default::default(),
        };
        let err = router.translate(&req).await.unwrap_err();
        assert!(!err.message.starts_with("api:"), "local routing must not call the cloud client: {}", err.message);
    }

    #[tokio::test]
    async fn a_waiting_translator_runs_the_named_model() {
        // No file exists, so the error names what the started engine looked for first.
        let req = TranslationRequest {
            text: "本日の会議を始めます。".into(),
            source_language: "ja".into(),
            target_language: "zh".into(),
            model: String::new(),
            prompt_version: 2,
            glossary: Default::default(),
        };
        for (model, missing) in [(kiku_mt::FIREFOX_MODEL_ID, "no-such-firefox"), (kiku_mt::LOCAL_MODEL_ID, "no-such-onnxruntime")] {
            let engine = Arc::new(
                LocalEngine::new(PathBuf::from("no-such-onnxruntime.dll"), PathBuf::from("no-such-m2m100"))
                    .with_firefox(PathBuf::from("no-such-firefox")),
            );
            let err = LocalTranslator::waiting(engine, model).translate(&req).await.unwrap_err();
            assert!(err.message.contains(missing), "{model}: {}", err.message);
        }
    }

    #[test]
    fn an_automatic_source_is_read_from_the_caption() {
        assert_eq!(local_source("auto", "Сегодня у нас совещание"), "ru");
        assert_eq!(local_source("auto", "Nous avons une réunion avec les clients"), "fr");
        assert_eq!(local_source("auto", "……"), "auto");
        assert_eq!(local_source("yue", "今天开会"), "yue");
    }
}
