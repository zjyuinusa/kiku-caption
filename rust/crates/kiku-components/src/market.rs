//! The model market's list: the online list fetched at most once a day and cached in the app
//! data folder, merged with the built-in catalog, and installs from that merged list.

use crate::catalog::ModelCatalogEntry;
use crate::coordinator::{InstallError, InstallRecord, ModelDownloadCoordinator, ModelInstallStatus};
use crate::download::follow_redirects_within;
use crate::http::RawHttpTransport;
use crate::manifest::{CATALOG_URL, CatalogManifest, MAX_MANIFEST_BYTES, ManifestEntry, MergedEntry, merge};
use crate::metadata::LocalizedText;
use crate::progress::InstallProgress;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const CACHE_FILE: &str = "model-catalog-cache.json";
/// Seconds between two automatic checks.
pub const CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;
const FETCH_TIMEOUT: Duration = Duration::from_secs(8);

// ---- installed models that are not built in ------------------------------------------------------

type Registered = Vec<(ModelCatalogEntry, Vec<String>)>;
static REGISTERED: RwLock<Registered> = RwLock::new(Vec::new());

fn registry() -> std::sync::RwLockReadGuard<'static, Registered> {
    REGISTERED.read().unwrap_or_else(|p| p.into_inner())
}

pub(crate) fn registered(id: &str) -> Option<ModelCatalogEntry> {
    registry().iter().find(|(e, _)| e.component_id.eq_ignore_ascii_case(id)).map(|(e, _)| e.clone())
}

pub(crate) fn registered_for(language: &str) -> Vec<ModelCatalogEntry> {
    registry().iter().filter(|(_, l)| l.iter().any(|x| x == language)).map(|(e, _)| e.clone()).collect()
}

/// Every language an installed model from the online list serves; `None` for any other id.
pub fn registered_languages(id: &str) -> Option<Vec<String>> {
    registry().iter().find(|(e, _)| e.component_id.eq_ignore_ascii_case(id)).map(|(_, l)| l.clone())
}

// ---- what the UI gets ----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketView {
    /// `builtin` or `online` (the fetched list, possibly from the cache).
    pub source: &'static str,
    /// When the online list was fetched (Unix seconds).
    pub updated_at: Option<u64>,
    /// The last check failed; the list shown is the fallback.
    pub check_failed: bool,
    pub models: Vec<MarketModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketModel {
    pub id: String,
    pub family: String,
    /// `asr`, `translation`, `vad`, `speaker`, `tts`, or something this build does not know.
    pub kind: String,
    pub engine: String,
    pub languages: Vec<String>,
    pub streaming: bool,
    pub size_label: String,
    pub speed: String,
    pub recommend_for: String,
    pub tags: Vec<String>,
    pub revision: String,
    /// The app version this model waits for; empty when this build is new enough.
    pub min_app_version: String,
    pub name: LocalizedText,
    pub help: LocalizedText,
    /// UI string key of a built-in model (its `.Tip` has technical details); empty otherwise.
    pub name_key: String,
    /// UI string key of the help text, when the catalog has one.
    pub help_key: String,
    pub builtin: bool,
    pub installed: bool,
    pub size_bytes: u64,
    pub total_bytes: u64,
    pub update_available: bool,
    /// This build cannot run the model; it cannot be downloaded.
    pub needs_newer_app: bool,
    /// A newer revision exists that needs a newer app; the one shown still works.
    pub newer_needs_app: bool,
    /// A session holds the model.
    pub in_use: bool,
    pub supports_hotwords: bool,
}

// ---- cache ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Cache {
    url: String,
    /// The app version that wrote it: another version checks again at once.
    app_version: String,
    checked_at: u64,
    fetched_at: Option<u64>,
    failed: bool,
    manifest: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
struct State {
    checked_at: u64,
    fetched_at: Option<u64>,
    failed: bool,
    manifest: Option<CatalogManifest>,
}

pub struct ModelMarket {
    cache_path: PathBuf,
    url: String,
    timeout: Duration,
    state: Mutex<State>,
    /// One fetch at a time.
    fetching: tokio::sync::Mutex<()>,
    publish: bool,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn is_list_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str() == Some("raw.githubusercontent.com") && u.port().is_none())
}

impl ModelMarket {
    /// Reads the cached list from `data_dir`. No network.
    pub fn open(data_dir: impl Into<PathBuf>) -> Self {
        let cache_path = data_dir.into().join(CACHE_FILE);
        let state = Self::read_cache(&cache_path).unwrap_or_default();
        Self { cache_path, url: CATALOG_URL.into(), timeout: FETCH_TIMEOUT, state: Mutex::new(state), fetching: tokio::sync::Mutex::new(()), publish: !cfg!(test) }
    }

    fn read_cache(path: &std::path::Path) -> Option<State> {
        if std::fs::metadata(path).ok()?.len() > 2 * MAX_MANIFEST_BYTES as u64 {
            return None;
        }
        let cache: Cache = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        if cache.url != CATALOG_URL {
            return None;
        }
        // The cache is checked like a fetched list.
        let manifest = cache.manifest.and_then(|v| CatalogManifest::parse(&serde_json::to_vec(&v).ok()?).ok());
        Some(State {
            checked_at: if cache.app_version == APP_VERSION { cache.checked_at } else { 0 },
            fetched_at: manifest.as_ref().and(cache.fetched_at),
            failed: cache.failed,
            manifest,
        })
    }

    fn write_cache(&self, state: &State) {
        let cache = Cache {
            url: self.url.clone(),
            app_version: APP_VERSION.into(),
            checked_at: state.checked_at,
            fetched_at: state.fetched_at,
            failed: state.failed,
            manifest: state.manifest.as_ref().and_then(|m| serde_json::to_value(m).ok()),
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.cache_path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let partial = self.cache_path.with_extension("json.partial");
            std::fs::write(&partial, serde_json::to_vec(&cache).map_err(std::io::Error::other)?)?;
            std::fs::rename(&partial, &self.cache_path)
        };
        if let Err(e) = write() {
            tracing::warn!(error = %e, "model list cache not written");
        }
    }

    fn state(&self) -> State {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Fetches the online list when the last check is a day old, or now with `force`. A failure
    /// keeps the list there was.
    pub async fn refresh(&self, coordinator: &ModelDownloadCoordinator, force: bool) {
        if !coordinator.remote_configured() {
            return;
        }
        self.refresh_at(coordinator.transport(), force, now_secs()).await;
    }

    async fn refresh_at(&self, transport: Arc<dyn RawHttpTransport>, force: bool, now: u64) {
        let _one = self.fetching.lock().await;
        let mut state = self.state();
        // A clock set back counts as due.
        let due = state.checked_at == 0 || now < state.checked_at || now - state.checked_at >= CHECK_INTERVAL_SECS;
        if !force && !due {
            return;
        }
        let result = match tokio::time::timeout(self.timeout, self.fetch(transport.as_ref())).await {
            Ok(r) => r,
            Err(_) => Err("timed out".into()),
        };
        state.checked_at = now;
        match result {
            Ok(manifest) => {
                tracing::info!(models = manifest.models.len(), "model list updated");
                state.manifest = Some(manifest);
                state.fetched_at = Some(now);
                state.failed = false;
            }
            Err(e) => {
                tracing::info!(error = %e, cached = state.manifest.is_some(), "model list not updated; keeping the current one");
                state.failed = true;
            }
        }
        self.write_cache(&state);
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = state;
    }

    async fn fetch(&self, transport: &dyn RawHttpTransport) -> Result<CatalogManifest, String> {
        let cancel = CancellationToken::new();
        let mut response = follow_redirects_within(transport, &self.url, false, 3, Some(is_list_url), &cancel).await.map_err(|e| e.to_string())?;
        if response.status != 200 {
            return Err(format!("HTTP {}", response.status));
        }
        if response.content_length.is_some_and(|n| n > MAX_MANIFEST_BYTES as u64) {
            return Err("model list is too large".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.body.next_chunk(&cancel).await.map_err(|e| e.to_string())? {
            if body.len() + chunk.len() > MAX_MANIFEST_BYTES {
                return Err("model list is too large".into());
            }
            body.extend_from_slice(&chunk);
        }
        CatalogManifest::parse(&body).map_err(|e| e.to_string())
    }

    fn recorded(coordinator: &ModelDownloadCoordinator) -> Vec<ManifestEntry> {
        coordinator
            .recorded_entries()
            .into_iter()
            .filter_map(|v| serde_json::from_value::<ManifestEntry>(v).ok())
            .filter(|e| e.validate().is_ok())
            .collect()
    }

    fn merged(&self, coordinator: &ModelDownloadCoordinator) -> Vec<MergedEntry> {
        merge(self.state().manifest.as_ref(), &Self::recorded(coordinator), APP_VERSION)
    }

    /// Makes the installed models that are not built in known to the catalog lookups.
    pub(crate) fn publish(&self, coordinator: &ModelDownloadCoordinator) {
        if self.publish {
            *REGISTERED.write().unwrap_or_else(|p| p.into_inner()) = Self::installed_extras(coordinator);
        }
    }

    fn installed_extras(coordinator: &ModelDownloadCoordinator) -> Registered {
        merge(None, &Self::recorded(coordinator), APP_VERSION)
            .into_iter()
            .filter(|m| !m.builtin)
            .filter_map(|m| Some((m.entry?, m.selectable)))
            .filter(|(e, _)| coordinator.catalog().is_installed(e))
            .collect()
    }

    fn status(coordinator: &ModelDownloadCoordinator, m: &MergedEntry) -> Option<ModelInstallStatus> {
        let entry = m.entry.as_ref()?;
        let mut status = coordinator.status(entry);
        let record = coordinator.installed_revision(entry);
        if let Some((before, before_revision)) = &m.previous {
            let old = coordinator.status(before);
            if old.installed {
                if !status.installed {
                    // The new revision adds files: the old copy is what is installed.
                    status = ModelInstallStatus { total_bytes: status.total_bytes, update_available: true, ..old };
                } else if *before_revision != m.info.revision || before.files != entry.files {
                    let installed_revision = record.flatten().unwrap_or_else(|| before_revision.clone());
                    status.update_available |= installed_revision != m.info.revision;
                }
            }
        }
        Some(status)
    }

    pub(crate) fn statuses(&self, coordinator: &ModelDownloadCoordinator) -> Vec<ModelInstallStatus> {
        self.merged(coordinator).iter().filter_map(|m| Self::status(coordinator, m)).collect()
    }

    pub fn view(&self, coordinator: &ModelDownloadCoordinator) -> MarketView {
        let state = self.state();
        let models = merge(state.manifest.as_ref(), &Self::recorded(coordinator), APP_VERSION)
            .into_iter()
            .map(|m| {
                let status = Self::status(coordinator, &m);
                let needs_newer_app = m.needs_newer_app();
                let total_bytes = m.info.total_bytes();
                let min_app_version = if m.info.fits_app(APP_VERSION) { String::new() } else { m.info.min_app_version.clone() };
                let i = m.info;
                MarketModel {
                    in_use: coordinator.in_use(&i.id),
                    family: i.family,
                    kind: i.kind,
                    engine: i.engine,
                    languages: i.languages,
                    streaming: i.streaming,
                    size_label: i.size_label,
                    speed: i.speed,
                    recommend_for: i.recommend_for,
                    tags: i.tags,
                    revision: i.revision,
                    min_app_version,
                    name: i.name.filled(),
                    help: i.help.filled(),
                    name_key: status.as_ref().map(|s| s.name_key.clone()).unwrap_or_default(),
                    help_key: status.as_ref().map(crate::metadata::help_key).unwrap_or_default(),
                    builtin: m.builtin,
                    installed: status.as_ref().is_some_and(|s| s.installed),
                    size_bytes: status.as_ref().map_or(0, |s| s.size_bytes),
                    total_bytes,
                    update_available: status.as_ref().is_some_and(|s| s.update_available),
                    needs_newer_app,
                    newer_needs_app: m.newer_needs_app,
                    supports_hotwords: status.as_ref().is_some_and(|s| s.supports_hotwords),
                    id: i.id,
                }
            })
            .collect();
        MarketView {
            source: if state.manifest.is_some() { "online" } else { "builtin" },
            updated_at: state.fetched_at,
            check_failed: state.failed,
            models,
        }
    }

    pub(crate) async fn install(
        &self,
        coordinator: &ModelDownloadCoordinator,
        id: &str,
        progress: &(dyn Fn(InstallProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<(), InstallError> {
        let id = id.trim();
        let m = self
            .merged(coordinator)
            .into_iter()
            .find(|m| m.info.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| InstallError::failed("unknown-component", "Unknown component id."))?;
        let Some(entry) = m.entry.as_ref() else {
            return Err(InstallError::failed("needs-newer-app", "This model needs a newer version of the app."));
        };
        let online = !m.builtin || m.differs_from_builtin;
        let record = InstallRecord {
            revision: Some(m.info.revision.clone()),
            entry: if online { serde_json::to_value(&m.info).ok() } else { None },
            restricted: online,
        };
        coordinator.install_recorded(entry, &record, progress, cancel).await?;
        self.publish(coordinator);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::ModelCatalog;
    use crate::coordinator::ModelDownloadOptions;
    use crate::download::{SecureDownloader, hex_lower};
    use crate::http::{RawResponse, Scripted, ScriptedTransport};
    use crate::manifest::tests::sample;
    use crate::usage::ModelUsageRegistry;
    use sha2::{Digest, Sha256};
    use std::path::Path;
    use std::sync::atomic::Ordering;

    fn reply(status: u16, body: &[u8]) -> Scripted {
        Scripted { status, content_length: Some(body.len() as u64), location: None, body: body.to_vec(), cancel_after_first: false }
    }

    fn list(models: Vec<ManifestEntry>) -> Vec<u8> {
        CatalogManifest { schema_version: 1, models }.to_json().into_bytes()
    }

    fn transport(steps: Vec<Scripted>) -> Arc<ScriptedTransport> {
        Arc::new(ScriptedTransport::new(steps))
    }

    fn coordinator(dir: &Path, steps: Vec<Scripted>) -> ModelDownloadCoordinator {
        ModelDownloadCoordinator::new(
            ModelCatalog::new(Some(dir.join("models"))),
            SecureDownloader::new(transport(steps), 5),
            Arc::new(ModelUsageRegistry::new()),
            ModelDownloadOptions::default(),
        )
    }

    /// A small model of a known engine.
    fn small(id: &str, revision: &str, model: &[u8]) -> ManifestEntry {
        let mut e = sample();
        e.id = id.into();
        e.revision = revision.into();
        for (f, body) in e.files.iter_mut().zip([model, b"tok".as_slice()]) {
            f.sha256 = hex_lower(&Sha256::digest(body));
            f.bytes = body.len() as u64;
        }
        e
    }

    fn find(view: &MarketView, id: &str) -> MarketModel {
        view.models.iter().find(|m| m.id == id).unwrap().clone()
    }

    #[tokio::test]
    async fn a_404_falls_back_to_the_builtin_list_and_waits_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let c = coordinator(dir.path(), vec![]);
        let market = ModelMarket::open(dir.path());
        let t = transport(vec![reply(404, b"404: Not Found"), reply(404, b"")]);
        market.refresh_at(t.clone(), false, 1_000).await;
        let view = market.view(&c);
        assert_eq!((view.source, view.updated_at, view.check_failed), ("builtin", None, true));
        assert_eq!(view.models.len(), ModelCatalog::entries().len());
        // Not again within a day, also after a restart; the button forces it.
        market.refresh_at(t.clone(), false, 1_000 + CHECK_INTERVAL_SECS - 1).await;
        ModelMarket::open(dir.path()).refresh_at(t.clone(), false, 2_000).await;
        assert_eq!(t.hits.load(Ordering::Relaxed), 1);
        market.refresh_at(t.clone(), true, 2_000).await;
        assert_eq!(t.hits.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn a_failed_check_keeps_the_cached_list() {
        let dir = tempfile::tempdir().unwrap();
        let c = coordinator(dir.path(), vec![]);
        let good = list(vec![sample()]);
        ModelMarket::open(dir.path()).refresh_at(transport(vec![reply(200, &good)]), false, 1_000).await;

        let market = ModelMarket::open(dir.path());
        let view = market.view(&c);
        assert_eq!((view.source, view.updated_at, view.check_failed), ("online", Some(1_000), false));

        let mut bad = sample();
        bad.files[0].url = "https://example.com/x".into();
        let mut huge = reply(200, &vec![b' '; MAX_MANIFEST_BYTES + 1]);
        huge.content_length = None;
        let away = Scripted { location: Some("https://example.com/catalog.json".into()), ..reply(302, b"") };
        let t = transport(vec![reply(500, b""), reply(200, b"<html>"), reply(200, &list(vec![bad])), huge, away]);
        for i in 1..=5 {
            market.refresh_at(t.clone(), false, 1_000 + i * CHECK_INTERVAL_SECS).await;
            let view = ModelMarket::open(dir.path()).view(&c);
            assert_eq!((view.source, view.updated_at, view.check_failed), ("online", Some(1_000), true), "case {i}");
            assert!(view.models.iter().any(|m| m.id == "sample-asr"));
        }
    }

    struct Silent;
    #[async_trait::async_trait]
    impl RawHttpTransport for Silent {
        async fn send_get(&self, _: &str, _: &CancellationToken) -> Result<RawResponse, crate::download::DownloadError> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn a_slow_server_times_out_and_a_tampered_cache_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let c = coordinator(dir.path(), vec![]);
        let mut market = ModelMarket::open(dir.path());
        market.timeout = Duration::from_millis(20);
        market.refresh_at(Arc::new(Silent), false, 1_000).await;
        assert!(market.view(&c).check_failed);

        market.refresh_at(transport(vec![reply(200, &list(vec![sample()]))]), true, 1_001).await;
        let path = dir.path().join(CACHE_FILE);
        let text = std::fs::read_to_string(&path).unwrap().replace("sample-asr", "../evil");
        std::fs::write(&path, text).unwrap();
        assert_eq!(ModelMarket::open(dir.path()).view(&c).source, "builtin");
        std::fs::write(&path, "garbage").unwrap();
        assert_eq!(ModelMarket::open(dir.path()).view(&c).source, "builtin");
    }

    #[tokio::test]
    async fn installs_updates_and_uninstalls_a_listed_model() {
        let dir = tempfile::tempdir().unwrap();
        let market = Arc::new(ModelMarket::open(dir.path()));
        let id = "market-test-model";
        market.refresh_at(transport(vec![reply(200, &list(vec![small(id, "1", b"one")]))]), true, 1_000).await;
        let away = Scripted { location: Some("https://example.com/x".into()), ..reply(302, b"") };
        let c = coordinator(dir.path(), vec![away, reply(200, b"one"), reply(200, b"tok"), reply(200, b"two")]).with_market(market.clone());
        let cancel = CancellationToken::new();

        assert!(!find(&market.view(&c), id).installed);
        assert_eq!(c.install_by_id(id, &|_| {}, &cancel).await.unwrap_err().code(), "host", "redirects stay on allowed hosts");
        c.install_by_id(id, &|_| {}, &cancel).await.unwrap();
        let m = find(&market.view(&c), id);
        assert!(m.installed && !m.update_available);
        let extras = ModelMarket::installed_extras(&c);
        assert_eq!((extras[0].0.component_id.as_str(), extras[0].1.as_slice()), (id, ["ja".to_string()].as_slice()));
        assert!(c.statuses().iter().any(|s| s.component_id == id && s.installed));

        let folder = dir.path().join("models").join(id);
        std::fs::write(folder.join("notes.txt"), b"mine").unwrap();
        std::fs::write(dir.path().join("models").join("outside.txt"), b"mine").unwrap();
        market.refresh_at(transport(vec![reply(200, &list(vec![small(id, "2", b"two")]))]), true, 2_000).await;
        assert!(find(&market.view(&c), id).update_available);
        c.install_by_id(id, &|_| {}, &cancel).await.unwrap();
        assert!(!find(&market.view(&c), id).update_available);
        assert_eq!(std::fs::read(folder.join("model.int8.onnx")).unwrap(), b"two");

        // Only the revision changes: an update that downloads nothing.
        market.refresh_at(transport(vec![reply(200, &list(vec![small(id, "3", b"two")]))]), true, 3_000).await;
        assert!(find(&market.view(&c), id).update_available);
        c.install_by_id(id, &|_| {}, &cancel).await.unwrap();
        assert!(!find(&market.view(&c), id).update_available);

        // Gone from the list: still there, still removable.
        market.refresh_at(transport(vec![reply(200, &list(vec![]))]), true, 4_000).await;
        assert!(find(&market.view(&c), id).installed);
        c.uninstall(&extras[0].0).unwrap();
        assert!(ModelMarket::installed_extras(&c).is_empty());
        assert!(folder.join("notes.txt").is_file() && dir.path().join("models").join("outside.txt").is_file());
    }

    #[tokio::test]
    async fn a_changed_builtin_model_offers_an_update_once_installed() {
        let dir = tempfile::tempdir().unwrap();
        let vad = ModelCatalogEntry::silero_vad();
        let mut next = ManifestEntry::from_builtin(&vad);
        next.revision = "next".into();
        next.files[0].sha256 = hex_lower(&Sha256::digest(b"vad2"));
        next.files[0].bytes = 4;
        let market = ModelMarket::open(dir.path());
        market.refresh_at(transport(vec![reply(200, &list(vec![next]))]), true, 1_000).await;
        let c = coordinator(dir.path(), vec![reply(200, b"vad2")]);
        assert!(!find(&market.view(&c), &vad.component_id).update_available);

        std::fs::create_dir_all(dir.path().join("models")).unwrap();
        std::fs::write(dir.path().join("models").join("silero_vad.onnx"), b"vad1").unwrap();
        assert!(find(&market.view(&c), &vad.component_id).update_available, "same size, other hash");
        market.install(&c, &vad.component_id, &|_| {}, &CancellationToken::new()).await.unwrap();
        assert!(!find(&market.view(&c), &vad.component_id).update_available);

        // The cache is lost: no way back is offered.
        std::fs::remove_file(dir.path().join(CACHE_FILE)).unwrap();
        let m = find(&ModelMarket::open(dir.path()).view(&c), &vad.component_id);
        assert!(m.installed && !m.update_available && m.revision == "next");
    }

    #[tokio::test]
    async fn unknown_engines_cannot_be_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        let market = ModelMarket::open(dir.path());
        let future = ManifestEntry { engine: "FutureEngine".into(), ..sample() };
        let later = ManifestEntry { id: "later-asr".into(), min_app_version: "999.0.0".into(), ..sample() };
        market.refresh_at(transport(vec![reply(200, &list(vec![future, later]))]), true, 1_000).await;
        let c = coordinator(dir.path(), vec![]);
        let m = find(&market.view(&c), "sample-asr");
        assert!(m.needs_newer_app && m.min_app_version.is_empty(), "no version is named that this build already has");
        assert_eq!(find(&market.view(&c), "later-asr").min_app_version, "999.0.0");
        let cancel = CancellationToken::new();
        assert_eq!(market.install(&c, "sample-asr", &|_| {}, &cancel).await.unwrap_err().code(), "needs-newer-app");
        assert_eq!(market.install(&c, "nope", &|_| {}, &cancel).await.unwrap_err().code(), "unknown-component");
    }
}
