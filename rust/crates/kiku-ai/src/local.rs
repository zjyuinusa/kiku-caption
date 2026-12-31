//! On-device translator: same [`Translator`] interface as the cloud client. Inference runs on
//! the M2M100 worker thread; glossary terms are applied as post-replacement.

use crate::chat::ApiError;
use crate::translation::{TranslationRequest, Translator};
use async_trait::async_trait;
use kiku_core::TranslationErrorCode;
use kiku_mt::{apply_glossary, MtError, TranslateWorker};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Lazily starts the local worker the first time a caption is translated on-device.
pub struct LocalEngine {
    onnxruntime: PathBuf,
    model_dir: PathBuf,
    worker: Mutex<Option<Arc<TranslateWorker>>>,
}

impl LocalEngine {
    pub fn new(onnxruntime: PathBuf, model_dir: PathBuf) -> Self {
        Self { onnxruntime, model_dir, worker: Mutex::new(None) }
    }

    pub fn model_dir(&self) -> &std::path::Path {
        &self.model_dir
    }

    /// Drops the worker (its thread ends and the model files are closed once in-flight
    /// translations finish), so the model can be uninstalled. The next caption starts it again.
    pub fn unload(&self) {
        self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn worker(&self) -> Result<Arc<TranslateWorker>, ApiError> {
        let mut slot = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            let started = TranslateWorker::start(&self.onnxruntime, self.model_dir.clone()).map_err(map_mt)?;
            *slot = Some(Arc::new(started));
        }
        Ok(Arc::clone(slot.as_ref().unwrap()))
    }
}

pub struct LocalTranslator {
    engine: Arc<LocalEngine>,
    wait: bool,
}

impl LocalTranslator {
    pub fn new(engine: Arc<LocalEngine>) -> Self {
        Self { engine, wait: false }
    }

    /// CLI measurements wait for a free worker slot instead of dropping.
    pub fn waiting(engine: Arc<LocalEngine>) -> Self {
        Self { engine, wait: true }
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
        let worker = self.engine.worker()?;
        let wait = self.wait;
        let text = req.text.clone();
        let tgt = req.target_language.clone();
        let stats = tokio::task::spawn_blocking(move || {
            if wait {
                worker.translate_wait(&text, &src, &tgt)
            } else {
                worker.translate(&text, &src, &tgt)
            }
        })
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
        MtError::Language(_) | MtError::ModelMissing(_) | MtError::Load(_) | MtError::Runtime(_) => {
            ApiError::new(TranslationErrorCode::InvalidConfig, e.to_string())
        }
        MtError::Translate(_) => ApiError::new(TranslationErrorCode::Unknown, e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_automatic_source_is_read_from_the_caption() {
        assert_eq!(local_source("auto", "Сегодня у нас совещание"), "ru");
        assert_eq!(local_source("auto", "Nous avons une réunion avec les clients"), "fr");
        assert_eq!(local_source("auto", "……"), "auto");
        assert_eq!(local_source("yue", "今天开会"), "yue");
    }
}
