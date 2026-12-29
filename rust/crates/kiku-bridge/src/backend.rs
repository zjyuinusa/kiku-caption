//! What the host (the desktop app or `kiku-cli serve`) provides. The bridge only sees a
//! [`CaptionEngine`] and a [`TranslatorHandle`]: whatever engine the host configures (local model,
//! segmented or streaming API) works here unchanged.

use crate::translate::TranslatorHandle;
use async_trait::async_trait;
use kiku_speech::CaptionEngine;
use std::any::Any;

/// A refusal with a stable code (`meeting_active`, `model_not_found`, ...) and a short message.
/// Messages must not contain secrets or caption text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeError {
    pub code: String,
    pub message: String,
}

impl BridgeError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// Static facts for `welcome`.
#[derive(Debug, Clone, PartialEq)]
pub struct BackendInfo {
    /// `local` or `api`.
    pub mode: String,
    /// Recognition languages `start_audio` accepts.
    pub languages: Vec<String>,
}

/// An engine ready to start, the language it will be started in, and anything that must live as
/// long as the session (model leases).
pub struct CaptionStart {
    pub engine: CaptionEngine,
    pub language: String,
    pub lease: Option<Box<dyn Any + Send>>,
}

#[async_trait]
pub trait BridgeBackend: Send + Sync + 'static {
    fn info(&self) -> BackendInfo;

    /// Why audio sessions are refused right now (for example a meeting is recording), or `None`.
    fn audio_unavailable(&self) -> Option<String> {
        None
    }

    /// Builds the engine for one extension audio session in `language`. Model loading may take
    /// seconds; it runs here, before `audio_started` is sent.
    async fn start_captions(&self, language: &str) -> Result<CaptionStart, BridgeError>;

    /// The translator, when a translation provider is configured and ready.
    fn translator(&self) -> Option<TranslatorHandle>;
}
