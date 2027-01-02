//! Downloadable components: a pinned catalog of sherpa-onnx models (local recognition, VAD,
//! speaker embeddings), an HTTPS downloader that verifies every file before it publishes it, and
//! environment probes (FFmpeg, the sherpa-onnx runtime, installed models). Nothing here loads a
//! model or starts a recognition session.

mod archive;
mod catalog;
mod coordinator;
mod cpu;
mod download;
mod http;
mod manifest;
mod market;
mod metadata;
mod probes;
mod progress;
mod security;
mod usage;

pub use catalog::{
    model_directory, ComponentArchive, ComponentFile, ComponentKind, GzipDecompression, LocalModelType, ModelCatalog, ModelCatalogEntry, FIREFOX_TRANSLATIONS, M2M100_418M,
    NEMOTRON_EN, NEMOTRON_JA, PARAKEET_EN, PARAKEET_JA, SILERO_VAD, SPEAKER_CAMPPLUS, SUPERTONIC_3, TINYASR_EN, TINYASR_JA, TINYASR_ZH, XASR_ZH, XASR_ZH_STREAMING,
};
pub use catalog::{SENSEVOICE_SMALL, WHISPER_BASE, WHISPER_MEDIUM, WHISPER_SMALL, WHISPER_TINY, WHISPER_TURBO};
pub use cpu::{CpuFacts, STRONG_CPU_CORES, VNNI_CPU_CORES};
pub use coordinator::{InstallError, ModelDownloadCoordinator, ModelDownloadOptions, ModelInstallStatus, VerificationLevel};
pub use download::{DownloadError, DownloadResult, DownloadSpec, SecureDownloader};
pub use http::{ChunkReader, RawHttpTransport, RawResponse, ReqwestTransport};
pub use probes::{
    check_environment, classify_tool, probe_sherpa_runtime, run_version, sherpa_runtime_dir, version_token, EnvironmentFacts,
    SherpaRuntimeProbe, ToolRun, SHERPA_RUNTIME_FILES,
};
pub use manifest::{CATALOG_URL, CatalogManifest, ManifestEntry, ManifestError, ManifestFile, is_allowed_download_url};
pub use market::{MarketModel, MarketView, ModelMarket, registered_languages};
pub use metadata::{LocalizedText, ModelMetadata, is_known_language, known_languages};
pub use progress::{InstallProgress, PHASE_DOWNLOADING, PHASE_EXTRACTING, PHASE_VERIFYING};
pub use security::{is_allowed_url, is_contained_within, is_safe_relative_install_path, is_valid_sha256, sanitize_url};
pub use usage::{ModelLease, ModelUsageRegistry};
