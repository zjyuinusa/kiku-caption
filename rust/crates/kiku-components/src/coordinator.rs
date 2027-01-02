//! One-click component install: every file of a catalog entry over HTTPS, each with its pinned
//! size and SHA-256. Files already in place with the right hash are kept; the others are fetched
//! into a staging directory next to them (`.<id>.staging`) and moved into place only when every
//! one of them has verified, so a failed or cancelled install or update leaves the installed
//! model as it was, and a retry only fetches what is still missing. Files published only inside a
//! release archive are taken out of the (pinned, verified) archive, which is deleted afterwards.
//!
//! **Updates.** After an install, `.<id>.manifest.json` in the install directory records the
//! SHA-256 of every file. When a newer catalog pins other files, [`ModelInstallStatus`] reports
//! `update_available` and installing the entry again replaces just the changed files. Models from
//! versions without a manifest count as current while every file has its pinned size.
//!
//! Logs carry component ids only, never the URL.

use crate::catalog::{ComponentKind, ModelCatalog, ModelCatalogEntry};
use crate::archive::{extract_tar_bz2, Member};
use crate::download::{sha256_file, DownloadError, DownloadSpec, SecureDownloader};
use crate::progress::{InstallProgress, PHASE_DOWNLOADING, PHASE_EXTRACTING, PHASE_VERIFYING};
use crate::usage::ModelUsageRegistry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct ModelDownloadOptions {
    pub enabled: bool,
    pub max_redirects: u32,
}

impl Default for ModelDownloadOptions {
    fn default() -> Self {
        Self { enabled: true, max_redirects: 5 }
    }
}

/// What the environment page shows for one catalog entry (`model_status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInstallStatus {
    pub component_id: String,
    pub kind: ComponentKind,
    pub name_key: String,
    pub installed: bool,
    /// Bytes of the entry's files currently on disk.
    pub size_bytes: u64,
    /// Download size of the whole entry.
    pub total_bytes: u64,
    /// The install directory (or the single file).
    pub path: Option<String>,
    pub verification_level: VerificationLevel,
    /// The local recognition language of a recognition model.
    pub language: Option<String>,
    /// Every caption language the model serves.
    pub languages: Vec<String>,
    pub family: String,
    pub size_label: String,
    /// Rough speed tier: `fast`, `medium` or `slow`.
    pub speed: String,
    /// UI string key of the help text.
    pub help_key: String,
    /// Dictionary hotwords bias this recognition model's decoding.
    pub supports_hotwords: bool,
    /// A streaming recognition model (decodes while speech goes on).
    pub streaming: bool,
    /// Installed, but the catalog of this version pins other files: installing again updates it.
    pub update_available: bool,
}

/// What `.<id>.manifest.json` records: the SHA-256 of each installed file, by file name.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    component_id: String,
    files: BTreeMap<String, String>,
    /// The model list revision installed (absent in older installs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    /// The model list entry of a model that is not built in, so it stays usable when the list
    /// no longer names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entry: Option<serde_json::Value>,
}

/// What an install from the model market records besides the hashes.
#[derive(Debug, Clone, Default)]
pub(crate) struct InstallRecord {
    pub revision: Option<String>,
    pub entry: Option<serde_json::Value>,
    /// The pins came from the online list: downloads and redirects stay on allowed hosts.
    pub restricted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VerificationLevel {
    /// Not (completely) on disk.
    None,
    /// Every file is present, but at least one differs in size from the catalog (placed by hand).
    StructureVerified,
    /// Every file is present with its pinned size (hashes were checked when downloading).
    Verified,
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("{message}")]
    Failed { code: String, message: String },
    #[error("cancelled")]
    Cancelled,
}

impl InstallError {
    pub fn code(&self) -> &str {
        match self {
            Self::Failed { code, .. } => code,
            Self::Cancelled => "cancelled",
        }
    }

    pub(crate) fn failed(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Failed { code: code.into(), message: message.into() }
    }
}

pub struct ModelDownloadCoordinator {
    catalog: ModelCatalog,
    downloader: SecureDownloader,
    usage: Arc<ModelUsageRegistry>,
    options: ModelDownloadOptions,
    market: Option<Arc<crate::market::ModelMarket>>,
}

impl ModelDownloadCoordinator {
    pub fn new(catalog: ModelCatalog, downloader: SecureDownloader, usage: Arc<ModelUsageRegistry>, options: ModelDownloadOptions) -> Self {
        Self { catalog, downloader, usage, options, market: None }
    }

    /// Installs by id follow `market`'s list from now on, and the models it installed that are
    /// not built in become known to [`ModelCatalog::find`] and [`ModelCatalog::local_models_for`].
    pub fn with_market(mut self, market: Arc<crate::market::ModelMarket>) -> Self {
        market.publish(&self);
        self.market = Some(market);
        self
    }

    pub fn market(&self) -> Option<&crate::market::ModelMarket> {
        self.market.as_deref()
    }

    pub(crate) fn transport(&self) -> Arc<dyn crate::http::RawHttpTransport> {
        self.downloader.transport()
    }

    pub(crate) fn in_use(&self, id: &str) -> bool {
        self.usage.is_in_use(id)
    }

    pub fn catalog(&self) -> &ModelCatalog {
        &self.catalog
    }

    pub fn remote_configured(&self) -> bool {
        self.options.enabled
    }

    /// Presence and size only: no network and no hashing.
    pub fn status(&self, entry: &ModelCatalogEntry) -> ModelInstallStatus {
        let mut on_disk = 0u64;
        let mut all_present = true;
        let mut all_pinned = true;
        for file in &entry.files {
            match self.catalog.file_path(entry, file).and_then(|p| std::fs::metadata(p).ok()).filter(|m| m.is_file() && m.len() > 0) {
                Some(meta) => {
                    on_disk += meta.len();
                    // Gzipped files land uncompressed; compare against the uncompressed pin.
                    all_pinned &= meta.len() == file.on_disk_bytes();
                }
                None => all_present = false,
            }
        }
        let path = match entry.files.as_slice() {
            [single] => self.catalog.file_path(entry, single),
            _ => self.catalog.install_dir(entry),
        };
        let verification_level = match (all_present, all_pinned) {
            (false, _) => VerificationLevel::None,
            (true, false) => VerificationLevel::StructureVerified,
            (true, true) => VerificationLevel::Verified,
        };
        let update_available = all_present
            && match self.read_manifest(entry) {
                // Compare against the hash of the file on disk: the uncompressed one for gzipped
                // files, the downloaded one otherwise.
                Some(manifest) => entry.files.iter().any(|f| {
                    let expected = match &f.gzip {
                        Some(g) => g.decompressed_sha256.as_str(),
                        None => f.sha256.as_str(),
                    };
                    !manifest.files.get(&f.name).is_some_and(|h| h.eq_ignore_ascii_case(expected))
                }),
                // Installed by a version without manifests (or by hand): judge by size.
                None => !all_pinned,
            };
        ModelInstallStatus {
            component_id: entry.component_id.clone(),
            kind: entry.kind,
            name_key: entry.name_key.clone(),
            installed: all_present,
            size_bytes: on_disk,
            total_bytes: entry.total_bytes(),
            path: path.map(|p| p.display().to_string()),
            verification_level,
            language: entry.language.clone(),
            languages: entry.languages.clone(),
            family: entry.family.clone(),
            size_label: entry.size_label.clone(),
            speed: entry.speed.clone(),
            help_key: entry.help_key(),
            supports_hotwords: entry.model_type.is_some_and(crate::LocalModelType::supports_hotwords),
            streaming: entry.is_streaming(),
            update_available,
        }
    }

    fn manifest_path(&self, entry: &ModelCatalogEntry) -> Option<PathBuf> {
        self.catalog.install_dir(entry).map(|d| d.join(format!(".{}.manifest.json", entry.component_id)))
    }

    fn read_manifest(&self, entry: &ModelCatalogEntry) -> Option<Manifest> {
        let text = std::fs::read(self.manifest_path(entry)?).ok()?;
        serde_json::from_slice::<Manifest>(&text).ok().filter(|m| m.component_id == entry.component_id)
    }

    /// Whether an install record exists, and the revision it names.
    pub(crate) fn installed_revision(&self, entry: &ModelCatalogEntry) -> Option<Option<String>> {
        self.read_manifest(entry).map(|m| m.revision)
    }

    /// The model list entries recorded by installs of models that are not built in.
    pub(crate) fn recorded_entries(&self) -> Vec<serde_json::Value> {
        let Some(root) = self.catalog.model_directory.as_ref() else { return Vec::new() };
        let Ok(dirs) = std::fs::read_dir(root) else { return Vec::new() };
        let mut out: Vec<(String, serde_json::Value)> = dirs
            .flatten()
            .filter(|d| d.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|d| {
                let folder = d.file_name().to_str()?.to_string();
                let id = ModelCatalog::entries().into_iter().find(|b| b.install_dir == folder).map_or(folder, |b| b.component_id);
                read_record(&d.path(), &id)
            })
            .collect();
        out.extend(ModelCatalog::entries().iter().filter(|b| b.install_dir.is_empty()).filter_map(|b| read_record(root, &b.component_id)));
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out.into_iter().map(|(_, e)| e).collect()
    }

    /// Records the catalog hashes of an entry whose files are all in place and verified. For
    /// gzipped files the stored hash is the uncompressed one (what actually sits on disk).
    fn write_manifest(&self, entry: &ModelCatalogEntry, record: &InstallRecord) -> std::io::Result<()> {
        let Some(path) = self.manifest_path(entry) else { return Ok(()) };
        let manifest = Manifest {
            revision: record.revision.clone(),
            entry: record.entry.clone(),
            component_id: entry.component_id.clone(),
            files: entry
                .files
                .iter()
                .map(|f| {
                    let hash = match &f.gzip {
                        Some(g) => g.decompressed_sha256.to_ascii_lowercase(),
                        None => f.sha256.to_ascii_lowercase(),
                    };
                    (f.name.clone(), hash)
                })
                .collect(),
        };
        let partial = path.with_extension("json.partial");
        std::fs::write(&partial, serde_json::to_vec_pretty(&manifest).map_err(std::io::Error::other)?)?;
        std::fs::rename(&partial, &path)
    }

    /// Status of every catalog entry, in catalog order.
    pub fn statuses(&self) -> Vec<ModelInstallStatus> {
        if let Some(market) = &self.market {
            return market.statuses(self);
        }
        ModelCatalog::entries().iter().map(|e| self.status(e)).collect()
    }

    /// Installs the entry with this catalog id.
    pub async fn install_by_id(
        &self,
        component_id: &str,
        progress: &(dyn Fn(InstallProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<(), InstallError> {
        if let Some(market) = &self.market {
            return market.install(self, component_id, progress, cancel).await;
        }
        let entry = ModelCatalog::find(component_id).ok_or_else(|| InstallError::failed("unknown-component", "Unknown component id."))?;
        self.install(&entry, progress, cancel).await
    }

    /// Removes an installed entry: its files, its manifest, leftover staging and `.gz` files, and
    /// its own directory when nothing else is left in it. The shared model root (entries whose
    /// `install_dir` is empty, such as the VAD) is never removed, only the entry's own files.
    /// Refused while the model is in use (a meeting holds a lease on it).
    pub fn uninstall_by_id(&self, component_id: &str) -> Result<(), InstallError> {
        let entry = ModelCatalog::find(component_id).ok_or_else(|| InstallError::failed("unknown-component", "Unknown component id."))?;
        self.uninstall(&entry)
    }

    pub fn uninstall(&self, entry: &ModelCatalogEntry) -> Result<(), InstallError> {
        if self.usage.is_in_use(&entry.component_id) {
            return Err(InstallError::failed("in-use", "The model is in use; stop recognition first."));
        }
        let dir = self.catalog.install_dir(entry).ok_or_else(|| InstallError::failed("no-model-dir", "The model directory is unknown."))?;
        let remove = |path: &std::path::Path| match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => {
                tracing::warn!(id = %entry.component_id, error = %e, "a model file could not be removed");
                Err(InstallError::failed("io", "A model file could not be removed; close any program using it and try again."))
            }
        };
        for file in &entry.files {
            let path = dir.join(&file.name);
            remove(&path)?;
            remove(&with_gz_suffix(&path))?;
        }
        if let Some(manifest) = self.manifest_path(entry) {
            remove(&manifest)?;
        }
        let _ = std::fs::remove_dir_all(dir.join(format!(".{}.staging", entry.component_id)));
        if !entry.install_dir.is_empty() && std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_none()) {
            let _ = std::fs::remove_dir(&dir);
        }
        if let Some(market) = &self.market {
            market.publish(self);
        }
        tracing::info!(id = %entry.component_id, "component uninstalled");
        Ok(())
    }

    /// Downloads every file in order. Progress covers the whole entry (all files together).
    pub async fn install(
        &self,
        entry: &ModelCatalogEntry,
        progress: &(dyn Fn(InstallProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<(), InstallError> {
        self.install_recorded(entry, &InstallRecord::default(), progress, cancel).await
    }

    pub(crate) async fn install_recorded(
        &self,
        entry: &ModelCatalogEntry,
        record: &InstallRecord,
        progress: &(dyn Fn(InstallProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<(), InstallError> {
        if !self.remote_configured() {
            return Err(InstallError::failed("no-source", "Component download is disabled."));
        }
        if self.catalog.install_dir(entry).is_none() {
            return Err(InstallError::failed("no-model-dir", "The model directory is unknown."));
        }
        if self.usage.is_in_use(&entry.component_id) {
            return Err(InstallError::failed("in-use", "The model is in use; stop recognition first."));
        }

        let no_dir = || InstallError::failed("no-model-dir", "The model directory is unknown.");
        let dir = self.catalog.install_dir(entry).ok_or_else(no_dir)?;
        let staging = dir.join(format!(".{}.staging", entry.component_id));
        let restricted;
        let downloader = if record.restricted {
            // A link in place of the model's folder could lead outside the model directory.
            let linked = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
            if (!entry.install_dir.is_empty() && linked(&dir)) || linked(&staging) {
                return Err(InstallError::failed("io", "The model folder is a link; refusing to write there."));
            }
            restricted = self.downloader.restricted(crate::manifest::is_allowed_download_url);
            &restricted
        } else {
            &self.downloader
        };
        let previous = self.read_manifest(entry);

        // A file already in place with its pinned hash is kept; the others are staged. Gzipped
        // files are matched against the uncompressed hash and size (what sits on disk).
        let mut pending = Vec::new();
        for file in &entry.files {
            let destination = self.catalog.file_path(entry, file).ok_or_else(no_dir)?;
            let (installed_sha, installed_size) = match &file.gzip {
                Some(g) => (g.decompressed_sha256.as_str(), g.decompressed_size_bytes),
                None => (file.sha256.as_str(), file.size_bytes),
            };
            if !has_hash(&destination, installed_size, installed_sha, cancel).await? {
                pending.push(Staged { file: file.clone(), staged: staging.join(&file.name), destination });
            }
        }
        let plain: u64 = pending.iter().filter(|p| p.file.archive_member.is_none()).map(|p| p.file.size_bytes).sum();
        let archive = match &entry.archive {
            Some(a) if pending.iter().any(|p| p.file.archive_member.is_some()) => a.size_bytes,
            _ => 0,
        };
        let total = plain + archive;
        tracing::info!(id = %entry.component_id, files = pending.len(), "downloading component");
        progress(InstallProgress::new(PHASE_DOWNLOADING, 0, Some(total)));
        let mut done = 0u64;
        for item in pending.iter().filter(|p| p.file.archive_member.is_none()) {
            // Gzipped: download to `<name>.gz`, verify the download, then decompress to `<name>`
            // and verify the uncompressed output.
            let download_destination = match item.file.gzip.is_some() {
                true => with_gz_suffix(&item.staged),
                false => item.staged.clone(),
            };
            let spec = DownloadSpec {
                url: item.file.url.clone(),
                expected_sha256: item.file.sha256.clone(),
                expected_size_bytes: Some(item.file.size_bytes),
                destination: download_destination.clone(),
                max_bytes: item.file.size_bytes,
                allow_insecure_http: false,
            };
            let before = done;
            let forward = move |p: InstallProgress| progress(InstallProgress::new(PHASE_DOWNLOADING, before + p.completed_bytes, Some(total)));
            downloader.download(&spec, &forward, cancel).await.map_err(map_download)?;
            if let Some(g) = &item.file.gzip {
                tracing::info!(id = %entry.component_id, file = %item.file.name, "decompressing gzipped file");
                let gz_in = download_destination.clone();
                let out = item.staged.clone();
                let expected_sha = g.decompressed_sha256.clone();
                let expected_size = g.decompressed_size_bytes;
                let job_cancel = cancel.clone();
                let result = tokio::task::spawn_blocking(move || {
                    decompress_gzip(&gz_in, &out, &expected_sha, expected_size, &job_cancel)
                })
                .await
                .map_err(|_| InstallError::failed("io", "The file could not be decompressed."))?;
                // Keep the `.gz` on failure (a retry reuses it); clean it up on success.
                if result.is_ok() {
                    let _ = tokio::fs::remove_file(&download_destination).await;
                }
                result.map_err(map_download)?;
            }
            done += item.file.size_bytes;
        }
        self.install_archive_members(downloader, entry, &pending, &staging, done, total, progress, cancel).await?;
        progress(InstallProgress::new(PHASE_VERIFYING, total, Some(total)));

        // Everything verified: move the staged files over the old ones.
        for item in &pending {
            std::fs::rename(&item.staged, &item.destination).map_err(|e| {
                tracing::warn!(id = %entry.component_id, error = %e, "a verified file could not be moved into place");
                InstallError::failed("io", "The file could not be written to disk.")
            })?;
        }
        let _ = std::fs::remove_dir_all(&staging);
        // Files an earlier revision of an online-list model installed and this one dropped. Only
        // names recorded by that install, only inside the model's own folder.
        if record.entry.is_some()
            && !entry.install_dir.is_empty()
            && let Some(old) = previous.filter(|m| m.entry.is_some())
        {
            for name in old.files.keys() {
                if entry.file(name).is_none() && crate::manifest::is_safe_name(name) {
                    let _ = std::fs::remove_file(dir.join(name));
                }
            }
        }
        if let Err(e) = self.write_manifest(entry, record) {
            tracing::warn!(id = %entry.component_id, error = %e, "component manifest not written");
        }
        tracing::info!(id = %entry.component_id, replaced = pending.len(), "component installed");
        Ok(())
    }
}

fn read_record(dir: &Path, id: &str) -> Option<(String, serde_json::Value)> {
    let path = dir.join(format!(".{id}.manifest.json"));
    if std::fs::metadata(&path).ok()?.len() > crate::manifest::MAX_MANIFEST_BYTES as u64 {
        return None;
    }
    let m: Manifest = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let entry = m.entry.filter(|e| m.component_id == id && e.get("id").and_then(|v| v.as_str()) == Some(id))?;
    Some((id.to_string(), entry))
}

/// One file to fetch: verified into `staged`, then moved to `destination`.
struct Staged {
    file: crate::catalog::ComponentFile,
    staged: PathBuf,
    destination: PathBuf,
}

/// The file exists with this size and SHA-256 (the size is checked first, so a changed file is
/// not hashed).
async fn has_hash(path: &Path, size: u64, sha256: &str, cancel: &CancellationToken) -> Result<bool, InstallError> {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == size) {
        return Ok(false);
    }
    Ok(sha256_file(path, cancel).await.map_err(map_download)?.eq_ignore_ascii_case(sha256))
}

impl ModelDownloadCoordinator {
    /// The pending `archive_member` files: the archive is downloaded into `staging` (verified
    /// like any file), the members are extracted and verified into `staging`, and the archive is
    /// deleted.
    #[allow(clippy::too_many_arguments)]
    async fn install_archive_members(
        &self,
        downloader: &SecureDownloader,
        entry: &ModelCatalogEntry,
        pending: &[Staged],
        staging: &Path,
        done: u64,
        total: u64,
        progress: &(dyn Fn(InstallProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<(), InstallError> {
        let missing: Vec<Member> = pending
            .iter()
            .filter_map(|p| {
                let path = p.file.archive_member.clone()?;
                Some(Member { path, destination: p.staged.clone(), sha256: p.file.sha256.clone(), size_bytes: p.file.size_bytes })
            })
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let archive = entry.archive.as_ref().ok_or_else(|| InstallError::failed("catalog", "The catalog entry has no archive."))?;
        let archive_path = staging.join(format!("{}.tar.bz2", entry.component_id));
        let spec = DownloadSpec {
            url: archive.url.clone(),
            expected_sha256: archive.sha256.clone(),
            expected_size_bytes: Some(archive.size_bytes),
            destination: archive_path.clone(),
            max_bytes: archive.size_bytes,
            allow_insecure_http: false,
        };
        let forward = move |p: InstallProgress| progress(InstallProgress::new(PHASE_DOWNLOADING, done + p.completed_bytes, Some(total)));
        downloader.download(&spec, &forward, cancel).await.map_err(map_download)?;

        let extract_total: u64 = missing.iter().map(|m| m.size_bytes).sum();
        progress(InstallProgress::new(PHASE_EXTRACTING, 0, Some(extract_total)));
        tracing::info!(id = %entry.component_id, files = missing.len(), "extracting component files from its archive");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<u64>();
        let job_cancel = cancel.clone();
        let job_archive = archive_path.clone();
        let job = tokio::task::spawn_blocking(move || {
            extract_tar_bz2(&job_archive, &missing, &job_cancel, &|n| {
                let _ = tx.send(n);
            })
        });
        // Progress arrives over the channel; it closes when the extraction ends.
        while let Some(n) = rx.recv().await {
            progress(InstallProgress::new(PHASE_EXTRACTING, n, Some(extract_total)));
        }
        let result = job.await.map_err(|_| InstallError::failed("io", "The archive could not be extracted."))?;
        // A verified archive is kept after a failure in a member (a retry reuses it); otherwise
        // it is only a download artifact.
        if result.is_ok() {
            let _ = tokio::fs::remove_file(&archive_path).await;
        }
        result.map_err(map_download)
    }
}

/// `<path>.gz`. Used as the staging name of a gzipped download.
fn with_gz_suffix(path: &Path) -> PathBuf {
    let mut out = path.as_os_str().to_os_string();
    out.push(".gz");
    PathBuf::from(out)
}

/// Decompresses `gz_in` into `<out>.partial` (checking size and SHA-256 as it streams), then
/// renames it to `out`. Blocking; call from `spawn_blocking`.
fn decompress_gzip(gz_in: &Path, out: &Path, expected_sha256: &str, expected_size: u64, cancel: &tokio_util::sync::CancellationToken) -> Result<(), DownloadError> {
    use crate::download::hex_lower;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = {
        let mut name = out.as_os_str().to_os_string();
        name.push(".partial");
        PathBuf::from(name)
    };
    let _ = std::fs::remove_file(&partial);
    let result = (|| {
        let src = std::fs::File::open(gz_in)?;
        let mut reader = flate2::read::GzDecoder::new(std::io::BufReader::new(src));
        let mut file = std::fs::File::create_new(&partial)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut written = 0u64;
        loop {
            if cancel.is_cancelled() {
                return Err(DownloadError::Cancelled);
            }
            let n = reader.read(&mut buf).map_err(|_| DownloadError::Validation {
                code: "gzip",
                message: "The gzipped file could not be decompressed.".into(),
            })?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > expected_size {
                return Err(DownloadError::Validation { code: "length", message: "Decompressed size exceeds the manifest size.".into() });
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n])?;
        }
        file.flush()?;
        drop(file);
        if written != expected_size {
            return Err(DownloadError::Validation { code: "length", message: "Decompressed size does not match the manifest size.".into() });
        }
        if !hex_lower(&hasher.finalize()).eq_ignore_ascii_case(expected_sha256) {
            return Err(DownloadError::Validation { code: "sha256", message: "Decompressed file failed SHA-256 verification.".into() });
        }
        let _ = std::fs::remove_file(out);
        std::fs::rename(&partial, out)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

fn map_download(error: DownloadError) -> InstallError {
    match error {
        DownloadError::Cancelled => InstallError::Cancelled,
        DownloadError::Validation { code, .. } => InstallError::failed(code, "The downloaded file failed validation."),
        DownloadError::Redirect { code, message } => InstallError::failed(code, message),
        DownloadError::Status(_) | DownloadError::Transport(_) => InstallError::failed("network", "The file could not be downloaded."),
        DownloadError::Io(_) => InstallError::failed("io", "The file could not be written to disk."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::ComponentFile;
    use crate::download::hex_lower;
    use crate::http::{Scripted, ScriptedTransport};
    use sha2::{Digest, Sha256};
    use std::sync::Mutex;

    fn file(name: &str, body: &[u8]) -> ComponentFile {
        ComponentFile {
            name: name.into(),
            url: format!("https://example.com/{name}"),
            sha256: hex_lower(&Sha256::digest(body)),
            size_bytes: body.len() as u64,
            archive_member: None,
            gzip: None,
        }
    }

    /// Two files that are only published inside `m.tar.bz2` (with a third file that is skipped).
    fn archive_entry(a: &[u8], b: &[u8]) -> (ModelCatalogEntry, Vec<u8>) {
        let tar = crate::archive::tests::tar_bz2(&[("m/a.onnx", a), ("m/test.wav", b"wav"), ("m/tokens.txt", b)]);
        let member = |name: &str, body: &[u8]| ComponentFile {
            archive_member: Some(format!("m/{name}")),
            url: String::new(),
            ..file(name, body)
        };
        let entry = ModelCatalogEntry {
            files: vec![member("a.onnx", a), member("tokens.txt", b)],
            archive: Some(crate::catalog::ComponentArchive {
                url: "https://example.com/m.tar.bz2".into(),
                sha256: crate::archive::tests::sha(&tar),
                size_bytes: tar.len() as u64,
            }),
            ..two_file_entry(a, b)
        };
        (entry, tar)
    }

    fn two_file_entry(a: &[u8], b: &[u8]) -> ModelCatalogEntry {
        ModelCatalogEntry {
            component_id: "test-model".into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.Test".into(),
            install_dir: "test-model".into(),
            model_type: Some(crate::catalog::LocalModelType::NemoStreamingTransducer),
            language: Some("ja".into()),
            languages: vec!["ja".into()],
            family: String::new(),
            streaming: false,
            size_label: String::new(),
            speed: String::new(),
            files: vec![file("model.onnx", a), file("tokens.txt", b)],
            archive: None,
        }
    }

    fn ok(body: &[u8]) -> Scripted {
        Scripted { status: 200, content_length: Some(body.len() as u64), location: None, body: body.to_vec(), cancel_after_first: false }
    }

    fn coordinator(dir: &std::path::Path, responses: Vec<Scripted>, usage: Arc<ModelUsageRegistry>, options: ModelDownloadOptions) -> ModelDownloadCoordinator {
        ModelDownloadCoordinator::new(
            ModelCatalog::new(Some(dir.to_path_buf())),
            SecureDownloader::new(Arc::new(ScriptedTransport::new(responses)), 5),
            usage,
            options,
        )
    }

    #[tokio::test]
    async fn installs_every_file_with_whole_entry_progress() {
        let dir = tempfile::tempdir().unwrap();
        let entry = two_file_entry(b"onnx-bytes", b"tok");
        let c = coordinator(dir.path(), vec![ok(b"onnx-bytes"), ok(b"tok")], Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        assert_eq!(c.status(&entry).verification_level, VerificationLevel::None);

        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        c.install(&entry, &move |p| sink.lock().unwrap().push(p), &CancellationToken::new()).await.unwrap();

        let status = c.status(&entry);
        assert!(status.installed);
        assert_eq!(status.verification_level, VerificationLevel::Verified);
        assert_eq!((status.size_bytes, status.total_bytes), (13, 13));
        assert_eq!(status.path.as_deref(), Some(dir.path().join("test-model").display().to_string().as_str()));
        assert_eq!(std::fs::read(dir.path().join("test-model").join("tokens.txt")).unwrap(), b"tok");

        let seen = seen.lock().unwrap();
        assert!(seen.iter().all(|p| p.total_bytes == Some(13)));
        assert!(seen.windows(2).all(|w| w[0].completed_bytes <= w[1].completed_bytes));
        assert_eq!(seen.last().unwrap().phase_key, PHASE_VERIFYING);
        assert!(seen.iter().any(|p| p.phase_key == PHASE_DOWNLOADING && p.completed_bytes == 13));
    }

    #[tokio::test]
    async fn uninstall_removes_the_files_and_the_empty_directory() {
        let dir = tempfile::tempdir().unwrap();
        let entry = two_file_entry(b"onnx-bytes", b"tok");
        let c = coordinator(dir.path(), vec![ok(b"onnx-bytes"), ok(b"tok")], Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        c.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap();
        assert!(c.status(&entry).installed);
        c.uninstall(&entry).unwrap();
        assert!(!c.status(&entry).installed);
        assert!(!dir.path().join("test-model").exists());
        // Uninstalling again is a no-op.
        c.uninstall(&entry).unwrap();
    }

    #[tokio::test]
    async fn uninstall_keeps_unrelated_files_and_refuses_a_model_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let entry = two_file_entry(b"onnx-bytes", b"tok");
        let usage = Arc::new(ModelUsageRegistry::new());
        let c = coordinator(dir.path(), vec![ok(b"onnx-bytes"), ok(b"tok")], usage.clone(), ModelDownloadOptions::default());
        c.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap();
        std::fs::write(dir.path().join("test-model").join("notes.txt"), b"mine").unwrap();
        let lease = usage.acquire("test-model");
        assert_eq!(c.uninstall(&entry).unwrap_err().code(), "in-use");
        assert!(c.status(&entry).installed);
        lease.release();
        c.uninstall(&entry).unwrap();
        assert!(!c.status(&entry).installed);
        assert!(dir.path().join("test-model").join("notes.txt").is_file(), "only the entry's own files are removed");
    }

    #[tokio::test]
    async fn a_bad_second_file_publishes_nothing_and_a_retry_reuses_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let entry = two_file_entry(b"onnx-bytes", b"tok");
        let usage = Arc::new(ModelUsageRegistry::new());
        let c = coordinator(dir.path(), vec![ok(b"onnx-bytes"), ok(b"XYZ")], usage.clone(), ModelDownloadOptions::default());
        let err = c.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap_err();
        assert_eq!(err.code(), "sha256");
        assert!(!c.status(&entry).installed);
        assert!(!dir.path().join("test-model").join("model.onnx").exists(), "nothing is moved into place before every file verifies");
        assert!(dir.path().join("test-model").join(".test-model.staging").join("model.onnx").is_file());

        // Only the missing file is fetched again: the transport has a single response.
        let retry = coordinator(dir.path(), vec![ok(b"tok")], usage, ModelDownloadOptions::default());
        retry.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap();
        assert!(retry.status(&entry).installed);
    }

    #[tokio::test]
    async fn archive_members_are_extracted_verified_and_the_archive_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let (entry, tar) = archive_entry(b"onnx-bytes", b"tok");
        assert_eq!((entry.total_bytes(), entry.download_bytes()), (13, tar.len() as u64));
        let c = coordinator(dir.path(), vec![ok(&tar)], Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        c.install(&entry, &move |p| sink.lock().unwrap().push(p), &CancellationToken::new()).await.unwrap();

        let model = dir.path().join("test-model");
        assert_eq!(std::fs::read(model.join("a.onnx")).unwrap(), b"onnx-bytes");
        assert_eq!(std::fs::read(model.join("tokens.txt")).unwrap(), b"tok");
        assert!(!model.join("test.wav").exists(), "members the catalog does not name are not written");
        let mut left: Vec<String> = std::fs::read_dir(&model).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [".test-model.manifest.json", "a.onnx", "tokens.txt"], "the archive and the staging directory are deleted");
        assert_eq!(c.status(&entry).verification_level, VerificationLevel::Verified);
        {
            let seen = seen.lock().unwrap();
            assert!(seen.iter().any(|p| p.phase_key == PHASE_EXTRACTING && p.completed_bytes == 13));
            assert_eq!(seen.last().unwrap().phase_key, PHASE_VERIFYING);
        }

        // Everything present with the right hash: no request at all (the transport has none).
        let again = coordinator(dir.path(), Vec::new(), Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        again.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap();
    }

    /// A single gzipped file with pinned download and uncompressed SHA-256.
    fn gzipped(name: &str, body: &[u8]) -> (ComponentFile, Vec<u8>) {
        use flate2::{write::GzEncoder, Compression};
        use std::io::Write;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(body).unwrap();
        let gz = encoder.finish().unwrap();
        let file = ComponentFile {
            name: name.into(),
            url: format!("https://example.com/{name}.gz"),
            sha256: hex_lower(&Sha256::digest(&gz)),
            size_bytes: gz.len() as u64,
            archive_member: None,
            gzip: Some(crate::catalog::GzipDecompression {
                decompressed_sha256: hex_lower(&Sha256::digest(body)),
                decompressed_size_bytes: body.len() as u64,
            }),
        };
        (file, gz)
    }

    #[tokio::test]
    async fn gzipped_files_are_decompressed_verified_and_the_gz_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (file, gz) = gzipped("asr.tzf", b"tinyasr model bytes");
        let entry = ModelCatalogEntry {
            component_id: "test-tiny".into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.Test".into(),
            install_dir: "test-tiny".into(),
            model_type: Some(crate::catalog::LocalModelType::TinyAsrOffline),
            language: Some("ja".into()),
            languages: vec!["ja".into()],
            family: String::new(),
            streaming: false,
            size_label: String::new(),
            speed: String::new(),
            files: vec![file],
            archive: None,
        };
        assert_eq!(entry.total_bytes(), b"tinyasr model bytes".len() as u64);
        assert_eq!(entry.download_bytes(), gz.len() as u64);
        let c = coordinator(dir.path(), vec![ok(&gz)], Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        c.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap();
        let out = dir.path().join("test-tiny").join("asr.tzf");
        assert_eq!(std::fs::read(&out).unwrap(), b"tinyasr model bytes");
        assert!(c.status(&entry).installed);
        // The `.gz` download is cleaned up and the staging directory is gone.
        assert!(!out.with_extension("tzf.gz").exists());
        assert!(!dir.path().join("test-tiny").join(".test-tiny.staging").exists());
        // Status reports update_available=false after a clean install (manifest written with the
        // uncompressed hash).
        assert!(!c.status(&entry).update_available);

        // Re-installing with no transport responses: the file is already on disk with the
        // uncompressed hash, nothing is fetched.
        let again = coordinator(dir.path(), Vec::new(), Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        again.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap();
    }

    #[tokio::test]
    async fn a_gzipped_download_whose_uncompressed_sha_mismatches_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (mut file, gz) = gzipped("asr.tzf", b"tinyasr model bytes");
        // Pin a wrong uncompressed SHA.
        file.gzip.as_mut().unwrap().decompressed_sha256 = "a".repeat(64);
        let entry = ModelCatalogEntry {
            component_id: "test-tiny".into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.Test".into(),
            install_dir: "test-tiny".into(),
            model_type: Some(crate::catalog::LocalModelType::TinyAsrOffline),
            language: Some("ja".into()),
            languages: vec!["ja".into()],
            family: String::new(),
            streaming: false,
            size_label: String::new(),
            speed: String::new(),
            files: vec![file],
            archive: None,
        };
        let c = coordinator(dir.path(), vec![ok(&gz)], Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        let err = c.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap_err();
        assert_eq!(err.code(), "sha256");
        assert!(!dir.path().join("test-tiny").join("asr.tzf").exists());
    }

    #[tokio::test]
    async fn an_archive_that_fails_its_hash_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (entry, mut tar) = archive_entry(b"onnx-bytes", b"tok");
        let last = tar.len() - 1;
        tar[last] ^= 0xff;
        let c = coordinator(dir.path(), vec![ok(&tar)], Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        assert_eq!(c.install(&entry, &|_| {}, &CancellationToken::new()).await.unwrap_err().code(), "sha256");
        assert!(!c.status(&entry).installed);
        assert!(!dir.path().join("test-model").join("a.onnx").exists());
    }

    /// The same entry as a newer catalog pins it: `model.onnx` changed, `tokens.txt` did not.
    fn newer(entry: &ModelCatalogEntry, model: &[u8]) -> ModelCatalogEntry {
        let mut next = entry.clone();
        next.files[0] = file("model.onnx", model);
        next
    }

    #[tokio::test]
    async fn a_changed_pin_offers_an_update_that_keeps_the_old_files_until_the_new_ones_verify() {
        let dir = tempfile::tempdir().unwrap();
        let usage = Arc::new(ModelUsageRegistry::new());
        let v1 = two_file_entry(b"model-v1", b"tok");
        coordinator(dir.path(), vec![ok(b"model-v1"), ok(b"tok")], usage.clone(), ModelDownloadOptions::default())
            .install(&v1, &|_| {}, &CancellationToken::new())
            .await
            .unwrap();
        let c = coordinator(dir.path(), Vec::new(), usage.clone(), ModelDownloadOptions::default());
        assert!(!c.status(&v1).update_available);

        // Same size, other hash: only the manifest tells.
        let v2 = newer(&v1, b"model-v2");
        let status = c.status(&v2);
        assert!(status.installed && status.update_available);

        // A download that fails its hash leaves v1 in place and still offers the update.
        let model = dir.path().join("test-model").join("model.onnx");
        let bad = coordinator(dir.path(), vec![ok(b"model-vX")], usage.clone(), ModelDownloadOptions::default());
        assert_eq!(bad.install(&v2, &|_| {}, &CancellationToken::new()).await.unwrap_err().code(), "sha256");
        assert_eq!(std::fs::read(&model).unwrap(), b"model-v1");
        assert!(bad.status(&v2).update_available);

        // Only the changed file is fetched (one response), then it replaces the old one.
        let good = coordinator(dir.path(), vec![ok(b"model-v2")], usage.clone(), ModelDownloadOptions::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        good.install(&v2, &move |p| sink.lock().unwrap().push(p), &CancellationToken::new()).await.unwrap();
        assert_eq!(std::fs::read(&model).unwrap(), b"model-v2");
        assert_eq!(std::fs::read(dir.path().join("test-model").join("tokens.txt")).unwrap(), b"tok");
        assert!(!good.status(&v2).update_available);
        assert!(!dir.path().join("test-model").join(".test-model.staging").exists());
        assert!(seen.lock().unwrap().iter().all(|p| p.total_bytes == Some(8)), "progress covers the changed file only");

        // Not while the model is loaded.
        let _lease = usage.acquire("test-model");
        let v3 = newer(&v1, b"model-v3");
        assert_eq!(good.install(&v3, &|_| {}, &CancellationToken::new()).await.unwrap_err().code(), "in-use");
    }

    #[test]
    fn without_a_manifest_an_install_is_current_while_every_file_has_its_pinned_size() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("test-model");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("model.onnx"), b"model-v1").unwrap();
        std::fs::write(folder.join("tokens.txt"), b"tok").unwrap();
        let c = coordinator(dir.path(), Vec::new(), Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        let v1 = two_file_entry(b"model-v1", b"tok");
        assert!(!c.status(&v1).update_available);
        // A newer pin of the same size cannot be told apart without hashing; another size can.
        assert!(!c.status(&newer(&v1, b"model-v2")).update_available);
        assert!(c.status(&newer(&v1, b"model-v2-longer")).update_available);
        // Not installed: nothing to update.
        assert!(!c.status(&ModelCatalogEntry { install_dir: "other".into(), ..v1 }).update_available);
    }

    #[tokio::test]
    async fn in_use_disabled_and_unknown_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let usage = Arc::new(ModelUsageRegistry::new());
        let _lease = usage.acquire(crate::catalog::SILERO_VAD);
        let c = coordinator(dir.path(), vec![ok(b"x")], usage, ModelDownloadOptions::default());
        let cancel = CancellationToken::new();
        assert_eq!(c.install_by_id("silero-vad", &|_| {}, &cancel).await.unwrap_err().code(), "in-use");
        assert_eq!(c.install_by_id("whisper-huge", &|_| {}, &cancel).await.unwrap_err().code(), "unknown-component");

        let disabled = coordinator(dir.path(), vec![ok(b"x")], Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions { enabled: false, ..Default::default() });
        assert!(!disabled.remote_configured());
        assert_eq!(disabled.install_by_id("silero-vad", &|_| {}, &cancel).await.unwrap_err().code(), "no-source");

        let nowhere = ModelDownloadCoordinator::new(
            ModelCatalog::new(None),
            SecureDownloader::new(Arc::new(ScriptedTransport::new(vec![ok(b"x")])), 5),
            Arc::new(ModelUsageRegistry::new()),
            ModelDownloadOptions::default(),
        );
        assert_eq!(nowhere.install_by_id("silero-vad", &|_| {}, &cancel).await.unwrap_err().code(), "no-model-dir");
    }

    #[test]
    fn statuses_cover_the_catalog_and_hand_placed_files_are_structure_verified() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("silero_vad.onnx"), vec![1u8; 32]).unwrap();
        let c = coordinator(dir.path(), Vec::new(), Arc::new(ModelUsageRegistry::new()), ModelDownloadOptions::default());
        let all = c.statuses();
        let ids: Vec<&str> = all.iter().map(|s| s.component_id.as_str()).collect();
        let ids = [&ids[..9], &ids[ids.len() - 5..]].concat();
        assert_eq!(
            ids,
            [
                "parakeet-tdt_ctc-0.6b-ja",
                "nemotron-3.5-asr-streaming-0.6b-560ms",
                "tinyasr-ja",
                "parakeet-tdt-0.6b-v3",
                "nemotron-speech-streaming-en-0.6b-560ms",
                "tinyasr-en-ru-uk",
                "x-asr-zh-en",
                "x-asr-zh-en-streaming-160ms",
                "tinyasr-zh",
                "silero-vad",
                "speaker-campplus",
                "m2m100-418m",
                "firefox-translations",
                "supertonic-3"
            ]
        );
        let vad = all.iter().find(|s| s.component_id == "silero-vad").unwrap();
        assert!(vad.installed);
        assert_eq!(vad.verification_level, VerificationLevel::StructureVerified);
        assert_eq!(vad.path.as_deref(), Some(dir.path().join("silero_vad.onnx").display().to_string().as_str()));
        assert!(vad.update_available, "without a manifest, a file of another size than the pin can be replaced by the pinned one");
        assert!(!all[0].installed);
        assert!(!all.last().unwrap().installed);
        assert_eq!(all[1].total_bytes, 682_215_356);
        // TinyASR total_bytes is the uncompressed size on disk.
        let tja = all.iter().find(|s| s.component_id == "tinyasr-ja").unwrap();
        assert_eq!(tja.total_bytes, 43_302_166 + 2_204_103);
        let legacy: Vec<&ModelInstallStatus> = all[..9].iter().chain(&all[all.len() - 3..]).collect();
        let languages: Vec<Option<&str>> = legacy.iter().map(|s| s.language.as_deref()).collect();
        assert_eq!(
            languages,
            [
                Some("ja"), Some("ja"), Some("ja"),
                Some("en"), Some("en"), Some("en"),
                Some("zh"), Some("zh"), Some("zh"),
                None, None, None,
            ]
        );
        let streaming: Vec<bool> = legacy.iter().map(|s| s.streaming).collect();
        assert_eq!(streaming, [false, true, false, false, true, false, false, true, false, false, false, false]);
        let local_count = all.iter().filter(|s| s.kind == crate::ComponentKind::LocalAsrModel).count();
        assert_eq!(local_count, 25);
        for s in all.iter().filter(|s| s.kind == crate::ComponentKind::LocalAsrModel) {
            assert_eq!(s.supports_hotwords, !matches!(s.family.as_str(), "whisper" | "sensevoice"), "{}", s.component_id);
            assert!(!s.languages.is_empty() && s.help_key.ends_with(".Help"));
        }
        assert!(!vad.supports_hotwords);
    }
}
