//! The online model list (`models/catalog.json` in the repository): its format, the safety rules
//! every entry must pass, and how it merges with the built-in catalog.
//!
//! The committed file is generated from the built-in catalog ([`CatalogManifest::builtin`]); a
//! test keeps the two equal. A fetched list is untrusted input: one entry that breaks a safety
//! rule rejects the whole list, and the app keeps the list it had.

use crate::catalog::{ComponentArchive, ComponentFile, ComponentKind, GzipDecompression, LocalModelType, ModelCatalog, ModelCatalogEntry};
use crate::metadata::{LocalizedText, known_languages, parse_engine};
use crate::security::is_valid_sha256;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The only place the online model list is fetched from.
pub const CATALOG_URL: &str = "https://raw.githubusercontent.com/zjyuinusa/kiku-caption/main/models/catalog.json";
pub const SCHEMA_VERSION: u32 = 1;
/// The oldest app version that reads this format.
pub const BUILTIN_MIN_APP_VERSION: &str = "0.0.1";

pub const MAX_MANIFEST_BYTES: usize = 512 * 1024;
pub const MAX_ENTRIES: usize = 200;
pub const MAX_FILES: usize = 32;
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_NAME_LEN: usize = 128;
const MAX_URL_LEN: usize = 2048;
const MAX_LABEL_CHARS: usize = 80;
const MAX_HELP_CHARS: usize = 300;
const MAX_TAGS: usize = 16;

const ALLOWED_HOSTS: [&str; 6] = [
    "huggingface.co",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "hf.co",
    "firefox-settings-attachments.cdn.mozilla.net",
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("model list is too large")]
    TooLarge,
    #[error("model list is not valid JSON: {0}")]
    Format(String),
    #[error("unsupported model list schema {0}")]
    Schema(u32),
    #[error("model list entry {id:?}: {reason}")]
    Entry { id: String, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogManifest {
    pub schema_version: u32,
    pub models: Vec<ManifestEntry>,
}

/// One model of the list. `kind` and `engine` stay text so that entries for engines this build
/// does not know still parse (they are shown as needing a newer app).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    pub id: String,
    #[serde(default)]
    pub family: String,
    /// `asr`, `translation`, `vad`, `speaker` or `tts`.
    pub kind: String,
    /// How the model is loaded: a `LocalModelType` name for `asr`.
    pub engine: String,
    /// Caption language codes (`zh`, `en`, `yue`, ...). Parsing drops codes this build does not know.
    #[serde(default, deserialize_with = "lenient_languages")]
    pub languages: Vec<String>,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub size_label: String,
    #[serde(default)]
    pub speed: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub recommend_for: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub revision: String,
    #[serde(default)]
    pub min_app_version: String,
    pub name: LocalizedText,
    #[serde(default)]
    pub help: LocalizedText,
    pub files: Vec<ManifestFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<ManifestArchive>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFile {
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
    /// `url` serves the file gzipped; the `decompressed*` pins then describe what is installed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gzip: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decompressed_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decompressed_bytes: Option<u64>,
    /// Path inside the entry's `archive` (whose URL `url` repeats).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_member: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestArchive {
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
}

// ---- safety rules ------------------------------------------------------------------------------

/// HTTPS on the default port, no credentials, and a host from the allowlist
/// (`huggingface.co`, `*.hf.co`, `github.com`, `objects.githubusercontent.com`,
/// `release-assets.githubusercontent.com`, `firefox-settings-attachments.cdn.mozilla.net`).
pub fn is_allowed_download_url(url: &str) -> bool {
    if url.len() > MAX_URL_LEN || !url.starts_with("https://") || url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return false;
    }
    let Ok(parsed) = url::Url::parse(url) else { return false };
    if parsed.scheme() != "https" || parsed.port().is_some() || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(url::Host::Domain(host)) = parsed.host() else { return false };
    (host != "hf.co" && ALLOWED_HOSTS.contains(&host))
        || host.strip_suffix(".hf.co").is_some_and(|sub| sub.split('.').all(|label| !label.is_empty()))
}

/// An id or file name: `[a-z0-9._-]`, no `..`, and nothing Windows would read differently.
pub fn is_safe_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return false;
    }
    if !name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-')) {
        return false;
    }
    // A leading dot is where the installer keeps its own files; Windows drops a trailing one.
    if name.contains("..") || name.starts_with('.') || name.ends_with('.') {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name);
    let numbered = stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.as_bytes()[3].is_ascii_digit();
    !(numbered || ["con", "prn", "aux", "nul"].contains(&stem))
}

fn is_safe_member(path: &str) -> bool {
    path.len() <= 512 && path.split('/').count() <= 8 && path.split('/').all(is_safe_name)
}

fn is_model_file(name: &str) -> bool {
    const EXECUTABLE: [&str; 16] = ["exe", "dll", "bat", "cmd", "com", "ps1", "vbs", "js", "msi", "scr", "lnk", "sys", "hta", "cpl", "jar", "reg"];
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or_default();
    // `.partial` and `.gz` are the installer's working suffixes.
    !EXECUTABLE.contains(&ext) && ext != "partial" && ext != "gz"
}

fn is_text(text: &str, max: usize) -> bool {
    text.chars().count() <= max && !text.chars().any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn is_token(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64 && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Unknown language codes (and anything that is not a code) are ignored, never an error.
fn lenient_languages<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let codes: Vec<&str> = value.as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
    Ok(known_languages(&codes))
}

fn is_pin(sha256: &str, bytes: u64) -> bool {
    sha256.len() == 64 && is_valid_sha256(sha256) && bytes > 0 && bytes <= MAX_FILE_BYTES
}

/// `major.minor.patch`.
pub fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let mut parts = v.split('.').map(|p| if !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()) { p.parse::<u32>().ok() } else { None });
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

fn kind_name(kind: ComponentKind) -> &'static str {
    match kind {
        ComponentKind::LocalAsrModel => "asr",
        ComponentKind::TranslationModel => "translation",
        ComponentKind::VadModel => "vad",
        ComponentKind::SpeakerModel => "speaker",
        ComponentKind::TtsModel => "tts",
    }
}

pub(crate) fn parse_kind(kind: &str) -> Option<ComponentKind> {
    [
        ComponentKind::LocalAsrModel,
        ComponentKind::TranslationModel,
        ComponentKind::VadModel,
        ComponentKind::SpeakerModel,
        ComponentKind::TtsModel,
    ]
    .into_iter()
    .find(|k| kind_name(*k) == kind)
}

impl ManifestFile {
    fn on_disk(&self) -> (&str, u64) {
        match (&self.decompressed_sha256, self.decompressed_bytes) {
            (Some(h), Some(b)) if self.gzip => (h, b),
            _ => (&self.sha256, self.bytes),
        }
    }
}

impl CatalogManifest {
    /// The list generated from the built-in catalog.
    pub fn builtin() -> Self {
        Self { schema_version: SCHEMA_VERSION, models: ModelCatalog::entries().iter().map(ManifestEntry::from_builtin).collect() }
    }

    pub fn to_json(&self) -> String {
        let mut json = serde_json::to_string_pretty(self).expect("the model list serializes");
        json.push('\n');
        json
    }

    /// Parses and validates a list.
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        // The version first: a newer format may not fit this build's types at all.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Head {
            schema_version: u32,
        }
        let head: Head = serde_json::from_slice(bytes).map_err(|e| ManifestError::Format(e.to_string()))?;
        if head.schema_version != SCHEMA_VERSION {
            return Err(ManifestError::Schema(head.schema_version));
        }
        let manifest: Self = serde_json::from_slice(bytes).map_err(|e| ManifestError::Format(e.to_string()))?;
        if manifest.models.len() > MAX_ENTRIES {
            return Err(ManifestError::TooLarge);
        }
        let mut seen = BTreeSet::new();
        for entry in &manifest.models {
            entry.validate()?;
            if !seen.insert(entry.id.as_str()) {
                return Err(entry.error("duplicate id"));
            }
        }
        Ok(manifest)
    }
}

impl ManifestEntry {
    pub fn from_builtin(entry: &ModelCatalogEntry) -> Self {
        let meta = entry.metadata();
        let archive_url = entry.archive.as_ref().map(|a| a.url.clone()).unwrap_or_default();
        Self {
            id: entry.component_id.clone(),
            family: meta.family,
            kind: kind_name(entry.kind).into(),
            engine: entry.engine(),
            languages: meta.languages,
            streaming: meta.streaming,
            size_label: meta.size_label,
            speed: meta.speed,
            recommend_for: meta.recommend_for,
            tags: meta.tags,
            revision: entry.revision(),
            min_app_version: BUILTIN_MIN_APP_VERSION.into(),
            name: meta.name,
            help: meta.help,
            files: entry
                .files
                .iter()
                .map(|f| ManifestFile {
                    name: f.name.clone(),
                    url: if f.archive_member.is_some() { archive_url.clone() } else { f.url.clone() },
                    sha256: f.sha256.clone(),
                    bytes: f.size_bytes,
                    gzip: f.gzip.is_some(),
                    decompressed_sha256: f.gzip.as_ref().map(|g| g.decompressed_sha256.clone()),
                    decompressed_bytes: f.gzip.as_ref().map(|g| g.decompressed_size_bytes),
                    archive_member: f.archive_member.clone(),
                })
                .collect(),
            archive: entry.archive.as_ref().map(|a| ManifestArchive { url: a.url.clone(), sha256: a.sha256.clone(), bytes: a.size_bytes }),
        }
    }

    fn error(&self, reason: impl Into<String>) -> ManifestError {
        ManifestError::Entry { id: self.id.chars().take(64).collect(), reason: reason.into() }
    }

    /// The safety rules. Says nothing about whether this build can run the model.
    pub fn validate(&self) -> Result<(), ManifestError> {
        let check = |ok: bool, reason: &str| if ok { Ok(()) } else { Err(self.error(reason)) };
        check(is_safe_name(&self.id), "invalid id")?;
        check(is_token(&self.kind) && is_token(&self.engine), "invalid kind or engine")?;
        check(is_token(&self.revision), "invalid revision")?;
        check(self.min_app_version.is_empty() || parse_version(&self.min_app_version).is_some(), "invalid minAppVersion")?;
        check([&self.family, &self.size_label, &self.speed, &self.recommend_for].iter().all(|t| is_text(t, MAX_LABEL_CHARS)), "invalid label")?;
        check(!self.name.is_empty() && self.name.all().iter().all(|t| is_text(t, MAX_LABEL_CHARS)), "invalid name")?;
        check(self.help.all().iter().all(|t| is_text(t, MAX_HELP_CHARS)), "invalid help")?;
        check(self.tags.len() <= MAX_TAGS && self.tags.iter().all(|t| is_text(t, 40)), "invalid tags")?;
        check(!self.files.is_empty() && self.files.len() <= MAX_FILES, "invalid number of files")?;
        if let Some(a) = &self.archive {
            check(is_allowed_download_url(&a.url), "archive URL is not allowed")?;
            check(is_pin(&a.sha256, a.bytes), "archive needs a SHA-256 and a size")?;
        }
        let mut names = BTreeSet::new();
        let mut total = 0u64;
        for f in &self.files {
            check(is_safe_name(&f.name) && is_model_file(&f.name), "invalid file name")?;
            check(names.insert(f.name.as_str()), "duplicate file name")?;
            check(is_allowed_download_url(&f.url), "file URL is not allowed")?;
            check(is_pin(&f.sha256, f.bytes), "file needs a SHA-256 and a size")?;
            match (f.gzip, &f.decompressed_sha256, f.decompressed_bytes) {
                (true, Some(h), Some(b)) => check(is_pin(h, b) && f.archive_member.is_none(), "invalid gzip pins")?,
                (false, None, None) => {}
                _ => return Err(self.error("invalid gzip pins")),
            }
            if let Some(member) = &f.archive_member {
                check(is_safe_member(member), "invalid archive member")?;
                check(self.archive.as_ref().is_some_and(|a| a.url == f.url), "archive member without its archive")?;
            }
            total += f.on_disk().1.max(f.bytes);
        }
        check(total <= MAX_ENTRY_BYTES, "model is too large")?;
        check(self.archive.is_none() || self.files.iter().any(|f| f.archive_member.is_some()), "archive without members")
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.on_disk().1).sum()
    }

    fn file_names(&self) -> BTreeSet<&str> {
        self.files.iter().map(|f| f.name.as_str()).collect()
    }

    /// Whether `other` installs different content (or calls itself another revision).
    pub fn differs_from(&self, other: &ManifestEntry) -> bool {
        let pins = |e: &ManifestEntry| -> BTreeSet<(String, String, u64)> {
            e.files.iter().map(|f| (f.name.clone(), f.on_disk().0.to_ascii_lowercase(), f.on_disk().1)).collect()
        };
        self.revision != other.revision || pins(self) != pins(other)
    }

    pub(crate) fn fits_app(&self, app_version: &str) -> bool {
        self.min_app_version.is_empty() || parse_version(&self.min_app_version) <= parse_version(app_version)
    }

    pub(crate) fn component_files(&self) -> Vec<ComponentFile> {
        self.files
            .iter()
            .map(|f| ComponentFile {
                name: f.name.clone(),
                url: if f.archive_member.is_some() { String::new() } else { f.url.clone() },
                sha256: f.sha256.to_ascii_lowercase(),
                size_bytes: f.bytes,
                archive_member: f.archive_member.clone(),
                gzip: match (&f.decompressed_sha256, f.decompressed_bytes) {
                    (Some(h), Some(b)) if f.gzip => Some(GzipDecompression { decompressed_sha256: h.to_ascii_lowercase(), decompressed_size_bytes: b }),
                    _ => None,
                },
            })
            .collect()
    }

    pub(crate) fn component_archive(&self) -> Option<ComponentArchive> {
        self.archive.as_ref().map(|a| ComponentArchive { url: a.url.clone(), sha256: a.sha256.to_ascii_lowercase(), size_bytes: a.bytes })
    }

    /// A model that is not built in, as this build would install it, with the local languages it
    /// can serve. `None` when this build cannot run it.
    pub(crate) fn to_new_entry(&self, builtin: &[ModelCatalogEntry], app_version: &str) -> Option<(ModelCatalogEntry, Vec<String>)> {
        // Only recognition models can be added: the other kinds are wired to fixed models.
        if !self.fits_app(app_version) || parse_kind(&self.kind) != Some(ComponentKind::LocalAsrModel) {
            return None;
        }
        let engine = parse_engine(&self.engine)?;
        let taken = builtin.iter().any(|b| {
            b.component_id.eq_ignore_ascii_case(&self.id)
                || b.install_dir.eq_ignore_ascii_case(&self.id)
                || (b.install_dir.is_empty() && b.files.iter().any(|f| f.name.eq_ignore_ascii_case(&self.id)))
        });
        if taken {
            return None;
        }
        let languages: Vec<String> = known_languages(&self.languages).into_iter().filter(|l| self.has_files_for(engine, l, builtin)).collect();
        let template = builtin.iter().find(|b| b.model_type == Some(engine)).or(builtin.first())?.clone();
        #[allow(clippy::needless_update)]
        let mut entry = ModelCatalogEntry {
            component_id: self.id.clone(),
            kind: ComponentKind::LocalAsrModel,
            name_key: String::new(),
            // Always its own folder, named by the (validated) id.
            install_dir: self.id.clone(),
            model_type: Some(engine),
            family: self.family.clone(),
            streaming: engine.is_streaming(),
            size_label: self.size_label.clone(),
            speed: self.speed.clone(),
            files: self.component_files(),
            archive: self.component_archive(),
            ..template
        };
        set_entry_languages(&mut entry, &languages)?;
        Some((entry, languages))
    }

    /// The files the engine's loader opens, learned from the built-in models of that engine: those
    /// every one of them has (or, when names depend on the language, those of the same language).
    fn has_files_for(&self, engine: LocalModelType, language: &str, builtin: &[ModelCatalogEntry]) -> bool {
        let peers: Vec<&ModelCatalogEntry> = builtin.iter().filter(|b| b.model_type == Some(engine)).collect();
        let Some(first) = peers.first() else { return true };
        let names = |e: &ModelCatalogEntry| -> BTreeSet<String> { e.files.iter().map(|f| f.name.clone()).collect() };
        let common = peers.iter().skip(1).fold(names(first), |acc, p| acc.intersection(&names(p)).cloned().collect());
        let has = self.file_names();
        if common.is_empty() || engine.is_tinyasr() {
            // The loader names its files after the language: only a known layout will do.
            return peers
                .iter()
                .filter(|p| p.served_languages().iter().any(|l| l == language))
                .any(|t| t.files.iter().all(|f| has.contains(f.name.as_str())));
        }
        // `bpe.vocab` is optional for the loader.
        common.iter().filter(|n| *n != "bpe.vocab").all(|n| has.contains(n.as_str()))
    }
}

/// Stores the languages of a model that is not built in on its catalog entry.
fn set_entry_languages(entry: &mut ModelCatalogEntry, languages: &[String]) -> Option<()> {
    let first = languages.first()?;
    entry.language = (languages.len() == 1).then(|| first.clone());
    entry.languages = languages.to_vec();
    Some(())
}

// ---- merging -----------------------------------------------------------------------------------

/// One model of the merged list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedEntry {
    /// What is shown and what a download fetches.
    pub info: ManifestEntry,
    /// What a download installs; `None` when this build cannot run the model.
    pub entry: Option<ModelCatalogEntry>,
    /// The model as it may already be on disk (built-in pins, or the recorded earlier install).
    pub previous: Option<(ModelCatalogEntry, String)>,
    /// Local languages the model can be chosen for.
    pub selectable: Vec<String>,
    pub builtin: bool,
    /// The online list pins another revision or other files than the built-in catalog.
    pub differs_from_builtin: bool,
    /// The online list has a revision of this (usable) model that needs a newer app.
    pub newer_needs_app: bool,
}

impl MergedEntry {
    pub fn needs_newer_app(&self) -> bool {
        self.entry.is_none()
    }
}

/// The local languages a built-in model can be chosen for.
fn builtin_languages(entry: &ModelCatalogEntry) -> Vec<String> {
    if entry.kind != ComponentKind::LocalAsrModel {
        return Vec::new();
    }
    entry.served_languages()
}

/// Built-in models first (updated from `remote` where it has a usable entry for them), then the
/// models only `remote` lists, then installed models `remote` no longer lists.
pub fn merge(remote: Option<&CatalogManifest>, installed: &[ManifestEntry], app_version: &str) -> Vec<MergedEntry> {
    let builtin = ModelCatalog::entries();
    let listed: &[ManifestEntry] = remote.map(|m| m.models.as_slice()).unwrap_or_default();
    let mut out = Vec::new();

    for b in &builtin {
        let own = ManifestEntry::from_builtin(b);
        let mut merged = MergedEntry {
            previous: Some((b.clone(), own.revision.clone())),
            info: own.clone(),
            entry: Some(b.clone()),
            selectable: builtin_languages(b),
            builtin: true,
            differs_from_builtin: false,
            newer_needs_app: false,
        };
        // An update keeps the layout the loader and the installed copy rely on.
        let fits = |r: &ManifestEntry| r.fits_app(app_version) && r.kind == own.kind && r.engine == own.engine && r.file_names() == own.file_names();
        // Without an online entry, a built-in model updated earlier stays at that revision.
        let kept = installed.iter().find(|r| r.id == b.component_id && fits(r));
        if let Some(r) = listed.iter().find(|r| r.id == b.component_id).or(kept) {
            if fits(r) {
                merged.differs_from_builtin = r.differs_from(&own);
                if merged.differs_from_builtin {
                    merged.entry = Some(ModelCatalogEntry { files: r.component_files(), archive: r.component_archive(), ..b.clone() });
                }
                merged.info = ManifestEntry {
                    // How the model runs is decided by this build.
                    streaming: own.streaming,
                    languages: own.languages.clone(),
                    ..r.clone()
                };
            } else {
                merged.newer_needs_app = true;
            }
        }
        out.push(merged);
    }

    let recorded = |id: &str| installed.iter().find(|e| e.id == id).and_then(|e| e.to_new_entry(&builtin, app_version).map(|(c, l)| (e, c, l)));
    let from_record = |(e, c, l): (&ManifestEntry, ModelCatalogEntry, Vec<String>)| MergedEntry {
        info: ManifestEntry { streaming: c.is_streaming(), languages: l.clone(), ..e.clone() },
        previous: Some((c.clone(), e.revision.clone())),
        entry: Some(c),
        selectable: l,
        builtin: false,
        differs_from_builtin: false,
        newer_needs_app: false,
    };
    for r in listed {
        if builtin.iter().any(|b| b.component_id == r.id) {
            continue;
        }
        let before = recorded(&r.id);
        match (r.to_new_entry(&builtin, app_version), before) {
            (Some((c, l)), before) => out.push(MergedEntry {
                info: ManifestEntry { streaming: c.is_streaming(), languages: l.clone(), ..r.clone() },
                previous: before.map(|(e, c, _)| (c, e.revision.clone())),
                entry: Some(c),
                selectable: l,
                builtin: false,
                differs_from_builtin: false,
                newer_needs_app: false,
            }),
            (None, Some(before)) => out.push(MergedEntry { newer_needs_app: true, ..from_record(before) }),
            (None, None) => out.push(MergedEntry {
                info: ManifestEntry { languages: known_languages(&r.languages), ..r.clone() },
                entry: None,
                previous: None,
                selectable: Vec::new(),
                builtin: false,
                differs_from_builtin: false,
                newer_needs_app: false,
            }),
        }
    }
    for e in installed {
        if !out.iter().any(|m| m.info.id == e.id)
            && let Some(before) = recorded(&e.id)
        {
            out.push(from_record(before));
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::catalog::{PARAKEET_JA, TINYASR_EN, XASR_ZH_STREAMING};

    pub(crate) fn sample() -> ManifestEntry {
        let mut e = ManifestEntry::from_builtin(&ModelCatalogEntry::parakeet_ja());
        e.id = "sample-asr".into();
        e.family = "Sample".into();
        e
    }

    fn parse_one(e: ManifestEntry) -> Result<CatalogManifest, ManifestError> {
        CatalogManifest::parse(CatalogManifest { schema_version: 1, models: vec![e] }.to_json().as_bytes())
    }

    fn rejected(change: impl FnOnce(&mut ManifestEntry)) -> bool {
        let mut e = sample();
        change(&mut e);
        matches!(parse_one(e), Err(ManifestError::Entry { .. }))
    }

    fn list(models: Vec<ManifestEntry>) -> CatalogManifest {
        CatalogManifest { schema_version: 1, models }
    }

    /// `models/catalog.json` is generated. To rewrite it after changing the built-in catalog:
    /// `KIKU_UPDATE_CATALOG=1 scripts/cargo-ucrt.sh test -p kiku-components committed_catalog`.
    #[test]
    fn committed_catalog_matches_the_builtin_one() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../models/catalog.json");
        let expected = CatalogManifest::builtin().to_json();
        if std::env::var_os("KIKU_UPDATE_CATALOG").is_some_and(|v| v == "1") {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &expected).unwrap();
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(
            committed == expected,
            "models/catalog.json is out of date; run `KIKU_UPDATE_CATALOG=1 scripts/cargo-ucrt.sh test -p kiku-components committed_catalog`"
        );
    }

    #[test]
    fn unknown_language_codes_are_ignored() {
        let mut v = serde_json::to_value(list(vec![sample()])).unwrap();
        v["models"][0]["languages"] = serde_json::json!(["sw", "yue", 7, "../x", "tr", "yue", "Klingon"]);
        let m = CatalogManifest::parse(v.to_string().as_bytes()).unwrap();
        assert_eq!(m.models[0].languages, ["yue", "tr"]);
        v["models"][0]["languages"] = serde_json::json!(["zh", "en", "ja", "ko", "yue", "es", "fr", "de", "pt", "it", "ru", "ar", "hi", "id", "vi", "th", "tr"]);
        assert_eq!(CatalogManifest::parse(v.to_string().as_bytes()).unwrap().models[0].languages.len(), 17);
        v["models"][0]["languages"] = serde_json::Value::Null;
        assert!(CatalogManifest::parse(v.to_string().as_bytes()).unwrap().models[0].languages.is_empty());
    }

    #[test]
    fn the_generated_list_parses_and_round_trips() {
        let m = CatalogManifest::builtin();
        assert_eq!(CatalogManifest::parse(m.to_json().as_bytes()).unwrap(), m);
        let v: serde_json::Value = serde_json::from_str(&m.to_json()).unwrap();
        assert_eq!(v["schemaVersion"], 1);
        for key in ["id", "family", "kind", "engine", "languages", "streaming", "sizeLabel", "speed", "revision", "minAppVersion", "name", "help", "files"] {
            assert!(v["models"][0].get(key).is_some(), "{key}");
        }
        // Converting back gives the same pins.
        for (b, e) in ModelCatalog::entries().iter().zip(&m.models) {
            assert_eq!(e.component_files(), b.files);
            assert_eq!(e.component_archive(), b.archive);
        }
    }

    #[test]
    fn broken_oversized_and_future_lists_are_refused() {
        assert!(matches!(CatalogManifest::parse(b"404: Not Found"), Err(ManifestError::Format(_))));
        assert_eq!(CatalogManifest::parse(br#"{"schemaVersion":2,"things":[]}"#), Err(ManifestError::Schema(2)));
        assert_eq!(CatalogManifest::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]), Err(ManifestError::TooLarge));
        let many: Vec<_> = (0..=MAX_ENTRIES).map(|i| ManifestEntry { id: format!("m{i}"), files: vec![sample().files[1].clone()], ..sample() }).collect();
        assert!(CatalogManifest::parse(serde_json::to_string(&list(many)).unwrap().as_bytes()).is_err());
        assert!(CatalogManifest::parse(list(vec![sample(), sample()]).to_json().as_bytes()).is_err());
        // A missing hash or size is a format error.
        let mut v = serde_json::to_value(list(vec![sample()])).unwrap();
        v["models"][0]["files"][0].as_object_mut().unwrap().remove("sha256");
        assert!(CatalogManifest::parse(v.to_string().as_bytes()).is_err());
        let mut v = serde_json::to_value(list(vec![sample()])).unwrap();
        v["models"][0]["files"][0].as_object_mut().unwrap().remove("bytes");
        assert!(CatalogManifest::parse(v.to_string().as_bytes()).is_err());
        // Unknown fields are ignored.
        let mut v = serde_json::to_value(list(vec![sample()])).unwrap();
        v["models"][0]["somethingNew"] = true.into();
        assert!(CatalogManifest::parse(v.to_string().as_bytes()).is_ok());
    }

    #[test]
    fn only_https_urls_on_allowed_hosts() {
        for ok in [
            "https://huggingface.co/a/b/resolve/c/d.onnx",
            "https://us.aws.cdn.hf.co/x",
            "https://github.com/k2-fsa/sherpa-onnx/releases/download/a/b",
            "https://objects.githubusercontent.com/x",
            "https://release-assets.githubusercontent.com/x?sig=1",
        ] {
            assert!(is_allowed_download_url(ok), "{ok}");
        }
        for bad in [
            "http://huggingface.co/a",
            "file:///c:/a",
            "https://example.com/a",
            "https://huggingface.co.evil.com/a",
            "https://evilhuggingface.co/a",
            "https://evilhf.co/a",
            "https://hf.co/a",
            "https://user@huggingface.co/a",
            "https://huggingface.co@evil.com/a",
            "https://huggingface.co:8443/a",
            "https://evil.com\\@huggingface.co/a",
            "https://raw.githubusercontent.com/a",
            "https://127.0.0.1/a",
            " https://huggingface.co/a",
            "",
        ] {
            assert!(!is_allowed_download_url(bad), "{bad}");
        }
        assert!(rejected(|e| e.files[0].url = "http://huggingface.co/a".into()));
        assert!(rejected(|e| e.files[0].url = "https://example.com/a".into()));
    }

    #[test]
    fn pins_names_and_caps_are_enforced() {
        assert!(parse_one(sample()).is_ok());
        assert!(rejected(|e| e.files[0].sha256 = "abc".into()));
        assert!(rejected(|e| e.files[0].sha256 = String::new()));
        assert!(rejected(|e| e.files[0].bytes = 0));
        assert!(rejected(|e| e.files[0].bytes = MAX_FILE_BYTES + 1));
        assert!(rejected(|e| e.files.clear()));
        assert!(rejected(|e| e.files[1].name = e.files[0].name.clone()));
        assert!(rejected(|e| e.files = (0..=MAX_FILES).map(|i| ManifestFile { name: format!("f{i}.bin"), ..e.files[0].clone() }).collect()));
        assert!(rejected(|e| e.files = (0..3).map(|i| ManifestFile { name: format!("f{i}.bin"), bytes: MAX_FILE_BYTES, ..e.files[0].clone() }).collect()));
        for bad in ["", "..", "../x", "a/b", "a\\b", "A", "a..b", ".hidden", "x.", "c:x", "con", "nul.txt", "com1.bin", "a b"] {
            assert!(!is_safe_name(bad), "{bad}");
            assert!(rejected(|e| e.id = bad.into()), "{bad}");
            assert!(rejected(|e| e.files[0].name = bad.into()), "{bad}");
        }
        assert!(is_safe_name("parakeet-tdt_ctc-0.6b-ja"));
        assert!(rejected(|e| e.files[0].name = "run.exe".into()));
        assert!(rejected(|e| e.files[0].gzip = true));
        assert!(rejected(|e| e.files[0].archive_member = Some("d/x.onnx".into())));
        assert!(rejected(|e| e.min_app_version = "soon".into()));
        assert!(rejected(|e| e.revision = String::new()));
        assert!(rejected(|e| e.name = LocalizedText::default()));
        assert!(rejected(|e| e.help.en = "x".repeat(MAX_HELP_CHARS + 1)));
        let mut archived = ManifestEntry::from_builtin(&ModelCatalog::find(XASR_ZH_STREAMING).unwrap());
        assert!(archived.validate().is_ok());
        archived.files[0].archive_member = Some("../x.onnx".into());
        assert!(archived.validate().is_err());
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn merging_the_generated_list_changes_nothing() {
        let plain = merge(None, &[], "0.0.1");
        let merged = merge(Some(&CatalogManifest::builtin()), &[], "0.0.1");
        assert_eq!(plain, merged);
        assert_eq!(plain.len(), ModelCatalog::entries().len());
        assert!(plain.iter().all(|m| m.builtin && !m.differs_from_builtin && !m.needs_newer_app()));
    }

    #[test]
    fn a_changed_revision_or_hash_updates_a_builtin_model_in_place() {
        let b = ModelCatalogEntry::parakeet_ja();
        let mut r = ManifestEntry::from_builtin(&b);
        r.revision = "next".into();
        let m = merge(Some(&list(vec![r.clone()])), &[], "0.0.1");
        assert!(m[0].differs_from_builtin);
        assert_eq!(m[0].info.revision, "next");

        r.revision = b.revision();
        r.files[0].sha256 = "a".repeat(64);
        let m = merge(Some(&list(vec![r])), &[], "0.0.1");
        let e = m[0].entry.as_ref().unwrap();
        assert!(m[0].differs_from_builtin);
        assert_eq!((e.component_id.as_str(), &e.install_dir, &e.name_key), (PARAKEET_JA, &b.install_dir, &b.name_key));
        assert_eq!(e.files[0].sha256, "a".repeat(64));
        assert_eq!(m[0].previous.as_ref().unwrap().0, b);
        assert_eq!(m.len(), ModelCatalog::entries().len(), "models the list omits stay");
    }

    #[test]
    fn new_models_of_known_engines_are_added() {
        let mut e = sample();
        e.languages = vec!["xx".into(), "ko".into(), "en".into(), "ja".into()];
        let m = merge(Some(&list(vec![e])), &[], "0.0.1");
        let added = m.last().unwrap();
        assert!(!added.builtin);
        assert_eq!(added.selectable, ["ko", "en", "ja"]);
        assert_eq!(added.info.languages, added.selectable);
        assert_eq!(added.entry.as_ref().unwrap().install_dir, "sample-asr");

        let mut tiny = ManifestEntry::from_builtin(&ModelCatalog::find(TINYASR_EN).unwrap());
        tiny.id = "tiny-next".into();
        assert!(!merge(Some(&list(vec![tiny.clone()])), &[], "0.0.1").last().unwrap().needs_newer_app());
        tiny.languages = vec!["ja".into()];
        assert!(merge(Some(&list(vec![tiny.clone()])), &[], "0.0.1").last().unwrap().needs_newer_app(), "the loader wants ja.tzf");
        tiny.languages = vec!["th".into()];
        assert!(merge(Some(&list(vec![tiny])), &[], "0.0.1").last().unwrap().needs_newer_app());
    }

    #[test]
    fn models_this_build_cannot_run_need_a_newer_app() {
        let cases: Vec<ManifestEntry> = vec![
            ManifestEntry { engine: "FutureEngine".into(), ..sample() },
            ManifestEntry { kind: "future-tts".into(), ..sample() },
            ManifestEntry { min_app_version: "9.0.0".into(), ..sample() },
            ManifestEntry { languages: vec!["xx".into()], ..sample() },
            ManifestEntry { files: vec![sample().files[0].clone()], ..sample() },
            ManifestEntry { id: "speaker".into(), ..sample() },
            ManifestEntry { id: "silero_vad.onnx".into(), ..sample() },
            ManifestEntry { id: "other-mt".into(), ..ManifestEntry::from_builtin(&ModelCatalogEntry::m2m100_418m()) },
        ];
        for c in cases {
            assert!(c.validate().is_ok());
            let m = merge(Some(&list(vec![c.clone()])), &[], "0.0.1");
            assert!(m.last().unwrap().needs_newer_app(), "{c:?}");
        }
        // A built-in model stays usable when its newer revision needs a newer app.
        let future = ManifestEntry { id: PARAKEET_JA.into(), min_app_version: "9.0.0".into(), ..sample() };
        let m = merge(Some(&list(vec![future])), &[], "0.0.1");
        assert!(m[0].newer_needs_app && !m[0].needs_newer_app());
        assert_eq!(m[0].entry, Some(ModelCatalogEntry::parakeet_ja()));
    }

    #[test]
    fn installed_models_survive_leaving_the_list() {
        let m = merge(None, &[sample()], "0.0.1");
        assert_eq!(m.last().unwrap().info.id, "sample-asr");
        assert!(!m.last().unwrap().needs_newer_app());

        let mut updated = ManifestEntry::from_builtin(&ModelCatalogEntry::parakeet_ja());
        updated.revision = "next".into();
        assert_eq!(merge(None, &[updated], "0.0.1")[0].info.revision, "next");
    }
}
