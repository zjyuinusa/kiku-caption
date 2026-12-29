//! Installs the Chinese local model (X-ASR streaming, taken out of its GitHub release archive) from
//! the real network into a temporary model directory, the way the environment page does it.
//! Skipped unless `KIKU_REAL_DOWNLOAD=1` (about 134 MB).

use kiku_components::{
    ModelCatalog, ModelCatalogEntry, ModelDownloadCoordinator, ModelDownloadOptions, ModelUsageRegistry, ReqwestTransport,
    SecureDownloader, VerificationLevel, PHASE_EXTRACTING,
};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn chinese_model_installs_from_its_release_archive() {
    if std::env::var("KIKU_REAL_DOWNLOAD").ok().as_deref() != Some("1") {
        eprintln!("skipped: set KIKU_REAL_DOWNLOAD=1");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let coordinator = ModelDownloadCoordinator::new(
        ModelCatalog::new(Some(dir.path().to_path_buf())),
        SecureDownloader::new(Arc::new(ReqwestTransport::new().unwrap()), 5),
        Arc::new(ModelUsageRegistry::new()),
        ModelDownloadOptions::default(),
    );
    let entry = ModelCatalogEntry::xasr_zh();
    let phases = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = phases.clone();
    let started = Instant::now();
    coordinator
        .install(&entry, &move |p| {
            let mut seen = sink.lock().unwrap();
            if seen.last() != Some(&p.phase_key) {
                seen.push(p.phase_key.clone());
            }
        }, &CancellationToken::new())
        .await
        .unwrap();
    eprintln!("installed in {:?}; phases {:?}", started.elapsed(), phases.lock().unwrap());
    let status = coordinator.status(&entry);
    assert_eq!(status.verification_level, VerificationLevel::Verified);
    assert_eq!(status.size_bytes, entry.total_bytes());
    assert!(phases.lock().unwrap().iter().any(|p| p == PHASE_EXTRACTING));
    let names: Vec<String> = std::fs::read_dir(dir.path().join(&entry.install_dir))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), entry.files.len(), "only the catalog's files remain: {names:?}");
}
