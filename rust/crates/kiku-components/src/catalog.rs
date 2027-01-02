//! The downloadable components (sherpa-onnx models). Every entry has a stable id and one or more
//! files, each with a pinned SHA-256 and size, so a file is accepted only when it is byte-for-byte
//! the expected one. A file is either a plain download (pinned HTTPS URL) or a member of the
//! entry's release archive (`.tar.bz2`, itself pinned by URL, SHA-256 and size), when the model
//! is published only as such an archive (see `crate::archive`).
//!
//! Layout under the model directory (`<app>/models/sherpa`):
//!
//! ```text
//! parakeet-tdt_ctc-0.6b-ja-int8/model.int8.onnx, tokens.txt
//! nemotron-3.5-asr-streaming-0.6b-560ms-int8/{encoder,decoder,joiner}.int8.onnx, tokens.txt
//! parakeet-tdt-0.6b-v3-int8/{encoder,decoder,joiner}.int8.onnx, tokens.txt, bpe.vocab
//! nemotron-speech-streaming-en-0.6b-560ms-int8/{encoder,decoder,joiner}.int8.onnx, tokens.txt
//! x-asr-zh-en-punct-int8/encoder.int8.onnx, decoder.onnx, joiner.int8.onnx, tokens.txt
//! x-asr-160ms-streaming-zh-en-punct-int8/encoder.int8.onnx, decoder.onnx, joiner.int8.onnx, tokens.txt
//! tinyasr-ja/ja.tzf, silero_vad.onnx
//! tinyasr-en-ru-uk/en-ru-uk.tzf, silero_vad.onnx
//! tinyasr-zh/zh.tzf, silero_vad.onnx
//! tinyasr-<pack>/<pack>.tzf, silero_vad.onnx
//! sensevoice-small-int8/model.int8.onnx, tokens.txt
//! whisper-<size>-int8/{encoder,decoder}.int8.onnx, tokens.txt
//! silero_vad.onnx
//! speaker/3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx
//! m2m100-418m-int8/{encoder,decoder}.int8.onnx, tokenizer.json
//! firefox-translations/model.*.intgemm.alphas.bin, lex.50.50.*.s2t.bin, *vocab.*.spm
//! sherpa-onnx-supertonic-3-tts-int8/{duration_predictor,text_encoder,vector_estimator,vocoder}.int8.onnx,
//!   tts.json, unicode_indexer.bin, voice.bin
//! ```
//!
//! Each recognition model lists the caption languages it serves. Japanese, English and Chinese
//! keep their first three models at the front: an offline one (the default, higher accuracy,
//! larger download), a streaming one (decodes while speech goes on; lower latency, needs a
//! stronger CPU), and TinyASR (the tiny INT4 Zipformer, ~35–50 MB on disk). Multilingual models
//! follow. The user picks one per language ([`ModelCatalog::resolve_local_model`]).
//!
//! TinyASR files are published gzipped (`<name>.tzf.gz`, `silero_vad.onnx.gz`) on Hugging Face.
//! The downloader verifies the gzip against its pinned SHA-256 and size, then decompresses in
//! place and verifies the uncompressed file against its own pinned SHA-256 and size
//! ([`ComponentFile::gzip`]).

use serde::Serialize;
use std::path::{Path, PathBuf};

#[path = "engines.rs"]
mod engines;
pub use engines::{SENSEVOICE_SMALL, WHISPER_BASE, WHISPER_MEDIUM, WHISPER_SMALL, WHISPER_TINY, WHISPER_TURBO};
use engines::codes;

/// Catalog id of NVIDIA Parakeet TDT-CTC 0.6B ja (CTC branch, int8): offline Japanese, the default.
pub const PARAKEET_JA: &str = "parakeet-tdt_ctc-0.6b-ja";
/// Catalog id of NVIDIA Nemotron 3.5 ASR streaming 0.6B (560 ms chunks, int8): streaming Japanese
/// and the other languages its card lists as usable out of the box.
pub const NEMOTRON_JA: &str = "nemotron-3.5-asr-streaming-0.6b-560ms";
/// Catalog id of NVIDIA Parakeet TDT 0.6B v3 (int8): offline English (the default) and other
/// European languages.
pub const PARAKEET_EN: &str = "parakeet-tdt-0.6b-v3";
/// Catalog id of NVIDIA Nemotron Speech Streaming EN 0.6B (560 ms chunks, int8): streaming English.
pub const NEMOTRON_EN: &str = "nemotron-speech-streaming-en-0.6b-560ms";
/// Catalog id of X-ASR zh-en (Zipformer transducer with punctuation, int8): offline Chinese, the
/// default.
pub const XASR_ZH: &str = "x-asr-zh-en";
/// Catalog id of X-ASR zh-en streaming (Zipformer transducer, 160 ms chunks, with punctuation,
/// int8): streaming Chinese.
pub const XASR_ZH_STREAMING: &str = "x-asr-zh-en-streaming-160ms";
/// Catalog id of the Silero VAD model.
pub const SILERO_VAD: &str = "silero-vad";
/// Catalog id of the 3D-Speaker CAM++ speaker-embedding model.
pub const SPEAKER_CAMPPLUS: &str = "speaker-campplus";
/// Catalog id of M2M100-418M (ONNX int8 encoder + merged quantized decoder) for local translation.
pub const M2M100_418M: &str = "m2m100-418m";
/// Catalog id of the Firefox (Bergamot) translation models: one bundle of the seven official
/// intgemm pairs for zh / en / ja / ko / fr / de, run natively by the vendored `fxtranslate` engine.
pub const FIREFOX_TRANSLATIONS: &str = "firefox-translations";
/// Catalog id of Supertonic 3 (int8) for local Japanese and English speech synthesis.
pub const SUPERTONIC_3: &str = "supertonic-3";
/// Catalog id of TinyASR Japanese (`models/ja.tzf.gz`, INT4 Zipformer).
pub const TINYASR_JA: &str = "tinyasr-ja";
/// Catalog id of TinyASR English and Russian (`models/en-ru-uk.tzf.gz`, INT4 Zipformer; FLEURS
/// WER 9.1 vs 11.4 % for `en-es-it-pt`).
pub const TINYASR_EN: &str = "tinyasr-en-ru-uk";
/// Catalog id of TinyASR Chinese (`models/zh.tzf.gz`, INT4 Zipformer).
pub const TINYASR_ZH: &str = "tinyasr-zh";

/// Hugging Face copies of the sherpa-onnx exports by the k2-fsa maintainer, each pinned to one commit.
const PARAKEET_JA_BASE: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt_ctc-0.6b-ja-35000-int8/resolve/bef18eb066808c90bd0f5df5be685767b0732de8";
const PARAKEET_EN_BASE: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/47ae16ffe8296c615b38407145d645adf5f9e8c0";
const XASR_ZH_BASE: &str = "https://huggingface.co/csukuangfj2/sherpa-onnx-x-asr-zipformer-transducer-zh-en-punct-int8-2026-06-03/resolve/ce812cc05d858539a68dd42e86f4fd7a9ce1acf0";
/// Hugging Face copy of the sherpa-onnx export of `nvidia/nemotron-3.5-asr-streaming-0.6b` (560 ms,
/// int8) by the k2-fsa maintainer, pinned to one commit. Same files as the GitHub release archive
/// `asr-models/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11.tar.bz2`.
const NEMOTRON_JA_BASE: &str = "https://huggingface.co/csukuangfj2/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11/resolve/ab43d895f5985b1bbab8b6eac8607fcdc05343f3";
/// Hugging Face copy of the sherpa-onnx export of `nvidia/nemotron-speech-streaming-en-0.6b` (560 ms,
/// int8) by the k2-fsa maintainer, pinned to one commit. Same files as the GitHub release archive
/// `asr-models/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25.tar.bz2`.
const NEMOTRON_EN_BASE: &str = "https://huggingface.co/csukuangfj2/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25/resolve/52056fdc070914a48dcd68b31b44d6a6f5b85902";
/// The sherpa-onnx streaming export of `GilgameshWind/X-ASR-zh-en` (160 ms, punctuation, int8) is
/// published only as a GitHub release archive (no per-file copy on Hugging Face, unlike the offline
/// export); this is its top directory, and `<dir>.tar.bz2` the asset name.
const XASR_ZH_STREAMING_ARCHIVE_DIR: &str = "sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05";
const SHERPA_RELEASES: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";
/// Xenova's ONNX export of `facebook/m2m100_418M`, pinned to one commit.
const M2M100_BASE: &str = "https://huggingface.co/Xenova/m2m100_418M/resolve/9c374f0b7aca709787cea97b047bfbbd1559d177";
/// TelegramMessenger/TinyASR on Hugging Face, pinned to one commit (Dec 2026 release).
const TINYASR_BASE: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models";
/// Hugging Face copy of the sherpa-onnx Supertonic 3 int8 export, pinned to one commit.
const SUPERTONIC_3_BASE: &str = "https://huggingface.co/csukuangfj2/sherpa-onnx-supertonic-3-tts-int8-2026-05-11/resolve/cca5a0e6c96e1d2c720986bf7e75fcc81dee3ae4";

pub use kiku_core::LocalModelType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ComponentKind {
    /// A local recognition model (`LocalCtc` caption mode), serving one or more languages.
    LocalAsrModel,
    /// Voice activity detection. Local and API caption modes both use it to cut speech.
    VadModel,
    /// Speaker embeddings for speaker labels.
    SpeakerModel,
    /// Local translation model (M2M100). Downloaded from the translation settings, not the
    /// environment page's recognition-model list.
    TranslationModel,
    /// Local speech synthesis model (Supertonic). Japanese and English only.
    TtsModel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentFile {
    /// Final file name inside the entry's install directory (uncompressed, e.g. `ja.tzf`).
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    /// Path of the file inside the entry's [`ComponentArchive`]; `None` when `url` is the file.
    pub archive_member: Option<String>,
    /// When set, `url` serves the file gzipped: `url` / `sha256` / `size_bytes` apply to the
    /// gzip download, and `gzip` pins the uncompressed output (what is written to `name`).
    pub gzip: Option<GzipDecompression>,
}

/// Pinned SHA-256 and size of the uncompressed file that a gzipped download expands to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GzipDecompression {
    pub decompressed_sha256: String,
    pub decompressed_size_bytes: u64,
}

impl ComponentFile {
    fn new(name: &str, url: String, sha256: &str, size_bytes: u64) -> Self {
        Self {
            name: name.into(),
            url,
            sha256: sha256.into(),
            size_bytes,
            archive_member: None,
            gzip: None,
        }
    }

    fn from_archive(name: &str, member: &str, sha256: &str, size_bytes: u64) -> Self {
        Self {
            name: name.into(),
            url: String::new(),
            sha256: sha256.into(),
            size_bytes,
            archive_member: Some(member.into()),
            gzip: None,
        }
    }

    /// A file published gzipped (`url` serves `<name>.gz`; the `.gz` is verified by the download
    /// pins, decompressed in place and the output verified against `uncompressed_sha256` /
    /// `uncompressed_size_bytes` before it replaces the installed file).
    fn new_gzipped(name: &str, url: String, download_sha256: &str, download_size_bytes: u64, uncompressed_sha256: &str, uncompressed_size_bytes: u64) -> Self {
        Self {
            name: name.into(),
            url,
            sha256: download_sha256.into(),
            size_bytes: download_size_bytes,
            archive_member: None,
            gzip: Some(GzipDecompression {
                decompressed_sha256: uncompressed_sha256.into(),
                decompressed_size_bytes: uncompressed_size_bytes,
            }),
        }
    }

    /// Size this file takes on disk (the uncompressed size when gzipped, else the download size).
    pub fn on_disk_bytes(&self) -> u64 {
        match &self.gzip {
            Some(g) => g.decompressed_size_bytes,
            None => self.size_bytes,
        }
    }
}

/// A release archive (`.tar.bz2`) the entry's `archive_member` files are taken from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentArchive {
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalogEntry {
    pub component_id: String,
    pub kind: ComponentKind,
    /// UI string key for the display name.
    pub name_key: String,
    /// Directory relative to the model directory ("" = the model directory itself).
    pub install_dir: String,
    /// How a recognition model is loaded (`None` for VAD / speaker models).
    pub model_type: Option<LocalModelType>,
    /// The one language older entries were listed under, or the only language of a newer one.
    /// [`Self::languages`] is the full list.
    pub language: Option<String>,
    /// The caption languages this model serves, as its model card states them.
    pub languages: Vec<String>,
    /// Model family id (`parakeet`, `nemotron`, `x-asr`, `tinyasr`, `whisper`, `sensevoice`,
    /// `m2m100`, ...).
    pub family: String,
    /// Decodes while speech goes on.
    pub streaming: bool,
    /// Short size name within the family (`small`, `0.6B`).
    pub size_label: String,
    /// Rough speed tier: `fast`, `medium` or `slow`.
    pub speed: String,
    pub files: Vec<ComponentFile>,
    /// Where the `archive_member` files come from.
    pub archive: Option<ComponentArchive>,
}

impl ModelCatalogEntry {
    pub fn parakeet_ja() -> Self {
        let file = |name: &str, sha256: &str, size: u64| ComponentFile::new(name, format!("{PARAKEET_JA_BASE}/{name}"), sha256, size);
        Self {
            component_id: PARAKEET_JA.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.ParakeetJa".into(),
            install_dir: "parakeet-tdt_ctc-0.6b-ja-int8".into(),
            model_type: Some(LocalModelType::NemoCtc),
            language: Some("ja".into()),
            languages: codes(&["ja"]),
            family: "parakeet".into(),
            streaming: false,
            size_label: "0.6B".into(),
            speed: "medium".into(),
            files: vec![
                file("model.int8.onnx", "3addd00ef5bd1742078389e540b77394e4a508bdf2f4c9ad1b4a76d93e76598e", 655_542_604),
                file("tokens.txt", "732f64c53909f2620c713f4106b487d92e6f54a6915b3cd3d1dbd32f9f4f392a", 28_557),
            ],
            archive: None,
        }
    }

    pub fn parakeet_en() -> Self {
        let file = |name: &str, sha256: &str, size: u64| ComponentFile::new(name, format!("{PARAKEET_EN_BASE}/{name}"), sha256, size);
        Self {
            component_id: PARAKEET_EN.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.ParakeetEn".into(),
            install_dir: "parakeet-tdt-0.6b-v3-int8".into(),
            model_type: Some(LocalModelType::NemoTransducer),
            language: Some("en".into()),
            languages: codes(&["en", "es", "fr", "de", "pt", "it", "ru"]),
            family: "parakeet".into(),
            streaming: false,
            size_label: "0.6B".into(),
            speed: "medium".into(),
            files: vec![
                file("encoder.int8.onnx", "269c3819b33395c9a85b68afa6378d76cb52ccb2f38cb9e657285c23e0a1ebe8", 653_312_901),
                file("decoder.int8.onnx", "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5", 11_845_274),
                file("joiner.int8.onnx", "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98", 6_355_277),
                file("tokens.txt", "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d", 93_939),
                // Lets sherpa-onnx cut English hotwords into the model's BPE pieces.
                file("bpe.vocab", "41d5e71b3591642eff088151efd7acd4e750124cc0054c8ba9fa3245187a4804", 117_408),
            ],
            archive: None,
        }
    }

    pub fn xasr_zh() -> Self {
        // The repository names the files after the training epoch; they are installed under the
        // names the loader expects.
        let file = |name: &str, remote: &str, sha256: &str, size: u64| ComponentFile::new(name, format!("{XASR_ZH_BASE}/{remote}"), sha256, size);
        Self {
            component_id: XASR_ZH.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.XasrZh".into(),
            install_dir: "x-asr-zh-en-punct-int8".into(),
            model_type: Some(LocalModelType::Transducer),
            language: Some("zh".into()),
            languages: codes(&["zh", "en"]),
            family: "x-asr".into(),
            streaming: false,
            size_label: "0.16B".into(),
            speed: "fast".into(),
            files: vec![
                file("encoder.int8.onnx", "encoder-epoch-99-avg-1.int8.onnx", "fe0198b52626f2a1012ebb6d6a7259c5137c4c964f3a524135e353f4687b5d14", 161_744_450),
                file("decoder.onnx", "decoder-epoch-99-avg-1.onnx", "a9fe7c320337e6f510809c028a8accf074d45f42aab852e2d29830babc41a3f9", 11_309_084),
                file("joiner.int8.onnx", "joiner-epoch-99-avg-1.int8.onnx", "aedb7fa697b2ab43f20499826fff7c997eea7d67db77be97769aeeeb726e63b3", 2_581_422),
                file("tokens.txt", "tokens.txt", "b818a60878b9aae978cbb8ad594acbd403d76d1af2e31ef4197c84e2dbdba27c", 58_806),
            ],
            archive: None,
        }
    }

    pub fn nemotron_ja() -> Self {
        let file = |name: &str, sha256: &str, size: u64| {
            ComponentFile::new(name, format!("{NEMOTRON_JA_BASE}/{name}"), sha256, size)
        };
        Self {
            component_id: NEMOTRON_JA.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.NemotronJa".into(),
            install_dir: "nemotron-3.5-asr-streaming-0.6b-560ms-int8".into(),
            model_type: Some(LocalModelType::NemoStreamingTransducer),
            language: Some("ja".into()),
            languages: codes(&["zh", "en", "ja", "ko", "es", "fr", "de", "pt", "it", "ru", "ar", "hi", "vi", "tr"]),
            family: "nemotron".into(),
            streaming: true,
            size_label: "0.6B".into(),
            speed: "medium".into(),
            files: vec![
                file(
                    "encoder.int8.onnx",
                    "012e9321373af99021415e0b0eb3ec827b4be3153be6f30d9b448fe65e896e68",
                    657_601_403,
                ),
                file(
                    "decoder.int8.onnx",
                    "19f9c98fc6d0a2c33a65a43b36fdb2e914c26c0aa9764be3aebc502a1e982fb0",
                    14_978_075,
                ),
                file(
                    "joiner.int8.onnx",
                    "4101c7c679a0bc30483794b27a059e34e79232aa2068d78d51231a22c8b0d7ce",
                    9_504_438,
                ),
                file(
                    "tokens.txt",
                    "729cc103155bafa785f9cd45746cd41cabe97eab7182fc04d594129587958f8a",
                    131_440,
                ),
            ],
            archive: None,
        }
    }

    pub fn nemotron_en() -> Self {
        let file = |name: &str, sha256: &str, size: u64| {
            ComponentFile::new(name, format!("{NEMOTRON_EN_BASE}/{name}"), sha256, size)
        };
        Self {
            component_id: NEMOTRON_EN.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.NemotronEn".into(),
            install_dir: "nemotron-speech-streaming-en-0.6b-560ms-int8".into(),
            model_type: Some(LocalModelType::NemoStreamingBpeTransducer),
            language: Some("en".into()),
            languages: codes(&["en"]),
            family: "nemotron".into(),
            streaming: true,
            size_label: "0.6B".into(),
            speed: "medium".into(),
            files: vec![
                file(
                    "encoder.int8.onnx",
                    "7d932213491ad355c6e5576705dc3494731a52af87d7a1b954559340147909d8",
                    652_916_849,
                ),
                file(
                    "decoder.int8.onnx",
                    "0be9702c2f427a2b6bb241d298e0d3836a558de1f5b9fd3018f1cce6e2b3fa98",
                    7_257_753,
                ),
                file(
                    "joiner.int8.onnx",
                    "a35eac38a22ebceb04d230ed7afe0d68f446ba6914a036b97f14fece95967e23",
                    1_735_862,
                ),
                file(
                    "tokens.txt",
                    "dc0b4584ab2e4ddbf888425c076c61b736e7356a015250db7d307e6f1a8188ff",
                    8_952,
                ),
            ],
            archive: None,
        }
    }

    pub fn xasr_zh_streaming() -> Self {
        let file = |name: &str, sha256: &str, size: u64| {
            ComponentFile::from_archive(name, &format!("{XASR_ZH_STREAMING_ARCHIVE_DIR}/{name}"), sha256, size)
        };
        Self {
            component_id: XASR_ZH_STREAMING.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.XasrZhStreaming".into(),
            install_dir: "x-asr-160ms-streaming-zh-en-punct-int8".into(),
            model_type: Some(LocalModelType::StreamingTransducer),
            language: Some("zh".into()),
            languages: codes(&["zh", "en"]),
            family: "x-asr".into(),
            streaming: true,
            size_label: "0.16B".into(),
            speed: "fast".into(),
            files: vec![
                file(
                    "encoder.int8.onnx",
                    "68633dced8b8891be5b9309496cd939bbeba9188f1c1774957196f11a491aa25",
                    155_278_641,
                ),
                file(
                    "decoder.onnx",
                    "a1cbc9eac2d5e3fb6617a218c67ad6daaa7f4e0fd225f08b2c22ab0413c8c257",
                    11_309_084,
                ),
                file(
                    "joiner.int8.onnx",
                    "aedb7fa697b2ab43f20499826fff7c997eea7d67db77be97769aeeeb726e63b3",
                    2_581_422,
                ),
                file(
                    "tokens.txt",
                    "b818a60878b9aae978cbb8ad594acbd403d76d1af2e31ef4197c84e2dbdba27c",
                    58_806,
                ),
            ],
            archive: Some(ComponentArchive {
                url: format!("{SHERPA_RELEASES}/asr-models/{XASR_ZH_STREAMING_ARCHIVE_DIR}.tar.bz2"),
                sha256: "8a6fca056e1a342546edd78be4d50274e2c01898e7b8ae8fc336f6410319c399".into(),
                size_bytes: 133_898_007,
            }),
        }
    }

    pub fn silero_vad() -> Self {
        Self {
            component_id: SILERO_VAD.into(),
            kind: ComponentKind::VadModel,
            name_key: "Models.SileroVad".into(),
            install_dir: String::new(),
            model_type: None,
            language: None,
            languages: codes(&[]),
            family: "silero".into(),
            streaming: false,
            size_label: "".into(),
            speed: "fast".into(),
            files: vec![ComponentFile::new(
                "silero_vad.onnx",
                format!("{SHERPA_RELEASES}/asr-models/silero_vad.onnx"),
                "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
                643_854,
            )],
            archive: None,
        }
    }

    pub fn m2m100_418m() -> Self {
        let file = |name: &str, remote: &str, sha256: &str, size: u64| ComponentFile::new(name, format!("{M2M100_BASE}/{remote}"), sha256, size);
        Self {
            component_id: M2M100_418M.into(),
            kind: ComponentKind::TranslationModel,
            name_key: "Models.M2m100".into(),
            install_dir: "m2m100-418m-int8".into(),
            model_type: None,
            language: None,
            languages: codes(&kiku_core::LOCAL_LANGUAGES),
            family: "m2m100".into(),
            streaming: false,
            size_label: "418M".into(),
            speed: "medium".into(),
            files: vec![
                file(
                    "encoder.int8.onnx",
                    "onnx/encoder_model_int8.onnx",
                    "b47e2d5f3fe1123a8916a30ac0cf648870faef00d33fbd06afa9a333d8a3c457",
                    284_068_198,
                ),
                file(
                    "decoder.int8.onnx",
                    "onnx/decoder_model_merged_quantized.onnx",
                    "007654bcabb6cea6fd3bde34ce933137b431330b3755781145d7b6906270b45a",
                    344_128_178,
                ),
                file("tokenizer.json", "tokenizer.json", "03d9e111731c2d71f39a2c2a88499743e4c251385d07f0384b4349a23ba54363", 7_988_527),
            ],
            archive: None,
        }
    }

    /// Mozilla Firefox Translations models for local translation: the seven official intgemm
    /// pairs the app uses (ja→en, zh→en, en→zh, en→ja, fr→en, de→en, ko→en). ja→zh, zh→ja and
    /// ko→zh go through English; other pairs are reported as unsupported. Each file URL is the
    /// fixed attachment from Mozilla's Remote Settings list (`mozilla/translations`
    /// `firefox-models`, v2.x), pinned by size and SHA-256.
    pub fn firefox_translations() -> Self {
        let file = |name: &str, url: &str, sha256: &str, size: u64| ComponentFile::new(name, url.to_string(), sha256, size);
        Self {
            component_id: FIREFOX_TRANSLATIONS.into(),
            kind: ComponentKind::TranslationModel,
            name_key: "Models.Firefox".into(),
            install_dir: "firefox-translations".into(),
            model_type: None,
            language: None,
            languages: codes(&["zh", "en", "ja", "ko", "fr", "de"]),
            family: "firefox".into(),
            streaming: false,
            size_label: "7 pairs".into(),
            speed: "fast".into(),
            files: vec![
                file("model.jaen.intgemm.alphas.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/2b066368-11b5-4cee-92e8-e6156b334f80.bin", "3a603e20bfe1be86071913f9e23ab5129075bc0a8490151020ac4821e4f17302", 43_977_787),
                file("lex.50.50.jaen.s2t.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/4e6b3270-8a2f-491d-b717-f99749328622.bin", "525f412f0d210536c2933c78ae395fa0bf2b5ee6cc5dda61ebc2e79410ebaee4", 9_348_172),
                file("vocab.jaen.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/6f4898e3-ebaa-4a79-a1af-93a4f65b96fa.spm", "5cb217758bae05877bb3f0c2f612e4e7c1e4cb03c10db11f4a47098d7ae62919", 1_443_222),
                file("model.zhen.intgemm.alphas.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/715efbde-c974-4696-981a-83c0c5f82ad5.bin", "5cd149601802fc8a18124a1c1306144dbbedc058630c4ddb2d53aa76fa9c7c06", 43_977_787),
                file("lex.50.50.zhen.s2t.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/ae5f53d2-59ec-4aad-944d-999e50d6a65c.bin", "8524dd4c93ffd7f0ae7be32f77a7c14fea7cdbbebe34ea6ad0ec368d5ddd8b13", 9_219_192),
                file("vocab.zhen.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/17ff5d42-6d4c-42f8-ad3c-b8042b5bafa7.spm", "dff594318ab7d8b7b60b844ab98ebe6b932ae8045fab15235404c787715965b3", 1_359_697),
                file("model.enzh.intgemm.alphas.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/a7ff7d5e-e67e-406c-a34b-a7edea35b10e.bin", "4e5accc141373565ddc8fa1565bceaa8d0c3482a82cab8131c719ebcc6c2157c", 43_849_787),
                file("lex.50.50.enzh.s2t.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/da8fccc0-31df-4665-9703-96d36606e019.bin", "4a5e5827788060f1d718a8132b69440929387514a045796e9b77f935db68c055", 6_506_248),
                file("srcvocab.enzh.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/ea98c52c-58dc-45d5-af23-38f2b029d020.spm", "bd9b65504acc6d9726dd281f7defc2adb7c2c22d0688fe2f84697de25197c8c5", 806_952),
                file("trgvocab.enzh.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/bddbda68-d4d2-4317-a0a1-119caa47525e.spm", "aded6993c36e440284d11cec3f6b8aef9c0e43188a772d80be342a713adf223d", 772_004),
                file("model.enja.intgemm.alphas.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/4e19636e-4644-4072-8a05-9ef695d4a3ae.bin", "59ae659f9bb63e4f81f474fe3c03d3f4499434b5f9e779fab7c12a45f31fd562", 43_849_787),
                file("lex.50.50.enja.s2t.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/87258444-8fac-4d3c-a175-9275e9d10ffa.bin", "edfb7eb47b98a2689b804ab3614c31b24f1257aa54b1154da3d85e1ae8152d9f", 4_128_360),
                file("srcvocab.enja.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/cdea5422-fe0d-4941-a653-ca090423e8f8.spm", "970c98d174fc01e0339fbabbf45af36a4be3f26f819ec1a5ea1189f71e091889", 796_275),
                file("trgvocab.enja.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/5c1a663f-5736-4100-b681-c6737fe79cb5.spm", "3b3d9f8f3a034d98d0a476f1794fa79c01e4e98a967ceb6777a66ba2d03ec1e1", 827_144),
                file("model.koen.intgemm.alphas.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/bf6d1f85-351f-4934-934d-8a7b0d118270.bin", "7cb30cbc0a86e242084756445268a2346136771c92b884d9b4ebb077f67d5507", 43_977_787),
                file("lex.50.50.koen.s2t.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/66a51334-41dd-4f08-bd22-6016035d6904.bin", "b26291f063ce216a74239275f0485534a38111203e59d42a2a56ba62d6eeb196", 8_617_516),
                file("vocab.koen.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/409950da-3a7f-4a0a-bd3e-9f655d7150eb.spm", "1c72b740ab793cdc3a8f16913dd6b4e806c77421077dd2d85edeb7be38418598", 1_410_063),
                file("model.fren.intgemm.alphas.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/8ef78b1c-df6c-49fc-8cae-cf8c0c2a6630.bin", "15f997bc0d13808b0b0fbd0786e684a3c8a52adcd8071844b76123fdacbf2b90", 31_561_787),
                file("lex.50.50.fren.s2t.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/c4d99496-81bf-480f-b0bb-3aebacdcbe8e.bin", "87c6752ea908f5f0347c10ac0cf7d80d9c2f4f20c81c90168f3e8230b56d4440", 4_824_120),
                file("vocab.fren.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/11ecb9da-60dd-4b39-aa12-27883099294b.spm", "783abf3abe075afdf8d85d233994bef2c3a064e935ab1bed946820aff6ac002a", 814_404),
                file("model.deen.intgemm.alphas.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/f44b1b1b-9df6-4ece-971e-0e5ce96fae54.bin", "3e6f7c2c2425d10824797270b382bee718ff34af2cab9308841c82ca46dc6f20", 31_561_787),
                file("lex.50.50.deen.s2t.bin", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/d0e4efcb-6145-43db-a69e-568904cc2925.bin", "113b98460468360cca68c042e1cddf49c4e1931cbb975ed04349c9a3bd607010", 4_945_796),
                file("vocab.deen.spm", "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/8ad4d93e-21e6-4862-81d5-c1c3a7d0767b.spm", "69f730becafa48e3bb2c244eab66456877c08959a02f2bd5519b5a3088b62f9c", 810_073),
            ],
            archive: None,
        }
    }

    /// Silero VAD v5/v6 (`silero_vad.onnx.gz`) as TinyASR expects it. Shipped inside each
    /// TinyASR entry's install directory so the app's own Silero VAD (an older v3/v4 export
    /// `sherpa-onnx` ships with) stays untouched; the file is tiny and TinyASR needs this
    /// specific revision.
    fn tinyasr_vad_file() -> ComponentFile {
        ComponentFile::new_gzipped(
            "silero_vad.onnx",
            format!("{TINYASR_BASE}/silero_vad.onnx.gz"),
            "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
            1_936_861,
            "f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31",
            2_204_103,
        )
    }

    pub fn tinyasr_ja() -> Self {
        Self {
            component_id: TINYASR_JA.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.TinyAsrJa".into(),
            install_dir: "tinyasr-ja".into(),
            model_type: Some(LocalModelType::TinyAsrOffline),
            language: Some("ja".into()),
            languages: codes(&["ja"]),
            family: "tinyasr".into(),
            streaming: false,
            size_label: "tiny".into(),
            speed: "fast".into(),
            files: vec![
                ComponentFile::new_gzipped(
                    "ja.tzf",
                    format!("{TINYASR_BASE}/ja.tzf.gz"),
                    "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7",
                    38_764_152,
                    "a26b9d0a81371d26fd8bb53feff6488051496d9843da86a74f5838dc560b6da8",
                    43_302_166,
                ),
                Self::tinyasr_vad_file(),
            ],
            archive: None,
        }
    }

    pub fn tinyasr_en() -> Self {
        Self {
            component_id: TINYASR_EN.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.TinyAsrEn".into(),
            install_dir: "tinyasr-en-ru-uk".into(),
            model_type: Some(LocalModelType::TinyAsrOffline),
            language: Some("en".into()),
            languages: codes(&["en", "ru"]),
            family: "tinyasr".into(),
            streaming: false,
            size_label: "tiny".into(),
            speed: "fast".into(),
            files: vec![
                ComponentFile::new_gzipped(
                    "en-ru-uk.tzf",
                    format!("{TINYASR_BASE}/en-ru-uk.tzf.gz"),
                    "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
                    33_400_935,
                    "78ab8bfdf294829dcc804ec9403283bb9ce4e69483ea59812c49ea5934b7ee69",
                    38_257_705,
                ),
                Self::tinyasr_vad_file(),
            ],
            archive: None,
        }
    }

    pub fn tinyasr_zh() -> Self {
        Self {
            component_id: TINYASR_ZH.into(),
            kind: ComponentKind::LocalAsrModel,
            name_key: "Models.TinyAsrZh".into(),
            install_dir: "tinyasr-zh".into(),
            model_type: Some(LocalModelType::TinyAsrOffline),
            language: Some("zh".into()),
            languages: codes(&["zh"]),
            family: "tinyasr".into(),
            streaming: false,
            size_label: "tiny".into(),
            speed: "fast".into(),
            files: vec![
                ComponentFile::new_gzipped(
                    "zh.tzf",
                    format!("{TINYASR_BASE}/zh.tzf.gz"),
                    "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59",
                    37_248_428,
                    "77e634e6b16298862169df056b9f279dc9d4fd13f982eccc4f690c86a35e1bdd",
                    49_852_403,
                ),
                Self::tinyasr_vad_file(),
            ],
            archive: None,
        }
    }

    pub fn supertonic_3() -> Self {
        let file = |name: &str, sha256: &str, size: u64| ComponentFile::new(name, format!("{SUPERTONIC_3_BASE}/{name}"), sha256, size);
        Self {
            component_id: SUPERTONIC_3.into(),
            kind: ComponentKind::TtsModel,
            name_key: "Models.Supertonic3".into(),
            install_dir: "sherpa-onnx-supertonic-3-tts-int8".into(),
            model_type: None,
            language: None,
            languages: codes(&["ja", "en"]),
            family: "supertonic".into(),
            streaming: false,
            size_label: "129MB".into(),
            speed: "medium".into(),
            files: vec![
                file("duration_predictor.int8.onnx", "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db", 3_700_147),
                file("text_encoder.int8.onnx", "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff", 36_416_150),
                file("vector_estimator.int8.onnx", "20cd86fa5c6effedfda0e7cffe5b0569ca401c440a0c3a1d72bf39286c0db3fd", 78_400_833),
                file("vocoder.int8.onnx", "e923d60f53f95eb1ce235f1dc33ec56d9c057823c96fa6f8acf98f32b0da6152", 25_991_073),
                file("tts.json", "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09", 8_253),
                file("unicode_indexer.bin", "8402ca48e5189a8950138580b0fff64db6f072f24ac07cd54ba8b2fbb9883b30", 262_144),
                file("voice.bin", "67d5209b0ee8ce6c74105ffbe12fe6a7628aea3b4ba2fcb308a4a67938a93ce8", 517_168),
            ],
            archive: None,
        }
    }

    pub fn speaker_campplus() -> Self {
        Self {
            component_id: SPEAKER_CAMPPLUS.into(),
            kind: ComponentKind::SpeakerModel,
            name_key: "Models.SpeakerCampplus".into(),
            install_dir: "speaker".into(),
            model_type: None,
            language: None,
            languages: codes(&[]),
            family: "3d-speaker".into(),
            streaming: false,
            size_label: "".into(),
            speed: "fast".into(),
            files: vec![ComponentFile::new(
                "3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx",
                // "recongition" is the release tag's actual spelling.
                format!(
                    "{SHERPA_RELEASES}/speaker-recongition-models/3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx"
                ),
                "e6af4d4c444f3dab01d991bb9b7d5af98eb979e329f6c8880a19d5553561ed25",
                28_281_139,
            )],
            archive: None,
        }
    }

    /// Size of the installed files (uncompressed sizes for the gzipped ones).
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(ComponentFile::on_disk_bytes).sum()
    }

    /// Bytes an install downloads: the plain files plus the archive (when any file is in it).
    /// Gzipped files count their download (compressed) size.
    pub fn download_bytes(&self) -> u64 {
        let plain: u64 = self.files.iter().filter(|f| f.archive_member.is_none()).map(|f| f.size_bytes).sum();
        let archive = match &self.archive {
            Some(a) if self.files.iter().any(|f| f.archive_member.is_some()) => a.size_bytes,
            _ => 0,
        };
        plain + archive
    }

    pub fn file(&self, name: &str) -> Option<&ComponentFile> {
        self.files.iter().find(|f| f.name == name)
    }

    /// A streaming recognition model (decodes while speech goes on).
    pub fn is_streaming(&self) -> bool {
        self.model_type.is_some_and(LocalModelType::is_streaming)
    }

    /// The lightweight TinyASR model (small download, INT4 Zipformer).
    pub fn is_tinyasr(&self) -> bool {
        self.model_type.is_some_and(LocalModelType::is_tinyasr)
    }

    /// Short machine-readable kind, used by the environment UI's segmented picker:
    /// `standard` (default offline), `streaming`, `tinyasr`, or `""` for shared components.
    pub fn local_kind(&self) -> &'static str {
        match self.model_type {
            Some(t) if t.is_streaming() => "streaming",
            Some(t) if t.is_tinyasr() => "tinyasr",
            Some(_) => "standard",
            None => "",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelCatalog {
    /// `<app>/models/sherpa` (or the configured override), `None` when not known yet.
    pub model_directory: Option<PathBuf>,
}

impl ModelCatalog {
    pub fn new(model_directory: Option<PathBuf>) -> Self {
        Self { model_directory }
    }

    /// Every known component, local recognition models first (those of earlier versions in their
    /// old order, then SenseVoice, Whisper and the further TinyASR packs).
    pub fn entries() -> Vec<ModelCatalogEntry> {
        let mut entries = vec![
            ModelCatalogEntry::parakeet_ja(),
            ModelCatalogEntry::nemotron_ja(),
            ModelCatalogEntry::tinyasr_ja(),
            ModelCatalogEntry::parakeet_en(),
            ModelCatalogEntry::nemotron_en(),
            ModelCatalogEntry::tinyasr_en(),
            ModelCatalogEntry::xasr_zh(),
            ModelCatalogEntry::xasr_zh_streaming(),
            ModelCatalogEntry::tinyasr_zh(),
        ];
        entries.extend(engines::added_entries());
        entries.extend([
            ModelCatalogEntry::silero_vad(),
            ModelCatalogEntry::speaker_campplus(),
            ModelCatalogEntry::m2m100_418m(),
            ModelCatalogEntry::firefox_translations(),
            ModelCatalogEntry::supertonic_3(),
        ]);
        entries
    }

    /// The local recognition models serving `language`, preferred first; none for an unknown
    /// language.
    pub fn local_models_for(language: &str) -> Vec<ModelCatalogEntry> {
        let Some(language) = kiku_core::local_language(language) else { return Vec::new() };
        let mut models: Vec<ModelCatalogEntry> =
            Self::entries_of(ComponentKind::LocalAsrModel).into_iter().filter(|e| e.serves(language)).collect();
        models.sort_by_key(|e| e.preference(language));
        // Installed models that only the online list names (none unless the app enabled it).
        models.extend(crate::market::registered_for(language));
        models
    }

    /// The languages `entry` can be chosen for, in table order.
    pub fn languages_of(entry: &ModelCatalogEntry) -> Vec<&'static str> {
        if entry.kind != ComponentKind::LocalAsrModel {
            return Vec::new();
        }
        kiku_core::LOCAL_LANGUAGES
            .into_iter()
            .filter(|l| Self::local_models_for(l).iter().any(|e| e.component_id == entry.component_id))
            .collect()
    }

    /// The default local model of a language: its first standard offline model (not TinyASR,
    /// not streaming).
    pub fn local_model_for(language: &str) -> Option<ModelCatalogEntry> {
        Self::local_models_for(language).into_iter().find(|e| !e.is_streaming() && !e.is_tinyasr())
    }

    /// The first streaming local model of a language.
    pub fn streaming_model_for(language: &str) -> Option<ModelCatalogEntry> {
        Self::local_models_for(language).into_iter().find(ModelCatalogEntry::is_streaming)
    }

    /// The first TinyASR local model of a language.
    pub fn tinyasr_model_for(language: &str) -> Option<ModelCatalogEntry> {
        Self::local_models_for(language).into_iter().find(ModelCatalogEntry::is_tinyasr)
    }

    /// The model `selected` names, when it serves `language`.
    pub fn selected_local_model(language: &str, selected: Option<&str>) -> Option<ModelCatalogEntry> {
        let id = selected?.trim();
        Self::local_models_for(language).into_iter().find(|e| e.component_id.eq_ignore_ascii_case(id))
    }

    /// The model `selected` names when it serves `language`, else the language's default.
    pub fn chosen_local_model(language: &str, selected: Option<&str>) -> Option<ModelCatalogEntry> {
        Self::selected_local_model(language, selected)
            .or_else(|| Self::local_model_for(language))
            .or_else(|| Self::local_models_for(language).into_iter().next())
    }

    /// The model to run for `language`: the chosen one ([`Self::chosen_local_model`]) when
    /// `installed`, else the first other installed model serving it, else none. Never changes
    /// the user's choice; only what runs now.
    pub fn resolve_local_model(language: &str, selected: Option<&str>, installed: impl Fn(&ModelCatalogEntry) -> bool) -> Option<ModelCatalogEntry> {
        let chosen = Self::chosen_local_model(language, selected)?;
        if installed(&chosen) {
            return Some(chosen);
        }
        Self::local_models_for(language).into_iter().find(|e| e.component_id != chosen.component_id && installed(e))
    }

    /// The entries of one kind (e.g. the choices for the local model selector).
    pub fn entries_of(kind: ComponentKind) -> Vec<ModelCatalogEntry> {
        Self::entries()
            .into_iter()
            .filter(|e| e.kind == kind)
            .collect()
    }

    /// Looks an entry up by its catalog id (case-insensitive, surrounding spaces ignored).
    pub fn find(component_id: &str) -> Option<ModelCatalogEntry> {
        let id = component_id.trim();
        Self::entries()
            .into_iter()
            .find(|e| e.component_id.eq_ignore_ascii_case(id))
            .or_else(|| crate::market::registered(id))
    }

    /// The directory the entry's files go into.
    pub fn install_dir(&self, entry: &ModelCatalogEntry) -> Option<PathBuf> {
        let base = self
            .model_directory
            .as_ref()
            .filter(|d| !d.as_os_str().is_empty())?;
        Some(if entry.install_dir.is_empty() {
            base.clone()
        } else {
            base.join(&entry.install_dir)
        })
    }

    /// Where one file of the entry is (or will be) stored.
    pub fn file_path(&self, entry: &ModelCatalogEntry, file: &ComponentFile) -> Option<PathBuf> {
        self.install_dir(entry).map(|d| d.join(&file.name))
    }

    /// Paths of all files when every one of them is present and non-empty, in catalog order.
    /// This is what a recognizer loads; it is a presence check only (hashes are verified when
    /// downloading).
    pub fn installed_files(&self, entry: &ModelCatalogEntry) -> Option<Vec<PathBuf>> {
        entry
            .files
            .iter()
            .map(|f| {
                self.file_path(entry, f)
                    .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0))
            })
            .collect()
    }

    pub fn is_installed(&self, entry: &ModelCatalogEntry) -> bool {
        self.installed_files(entry).is_some()
    }

    /// Path of one named file of an installed entry (e.g. `tokens.txt`).
    pub fn installed_file(&self, entry: &ModelCatalogEntry, name: &str) -> Option<PathBuf> {
        let file = entry.file(name)?;
        self.installed_files(entry)?;
        self.file_path(entry, file)
    }
}

/// `<base>/models/sherpa`, or `configured` when set (a relative path is resolved against `base`).
pub fn model_directory(base: &Path, configured: Option<&str>) -> PathBuf {
    match configured.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => base.join(dir),
        None => base.join("models").join("sherpa"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{is_allowed_url, is_safe_relative_install_path, is_valid_sha256};

    #[test]
    fn catalog_ids_are_stable_and_every_file_is_pinned() {
        let ids: Vec<String> = ModelCatalog::entries().into_iter().map(|e| e.component_id).collect();
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), ids.len(), "ids are unique");
        assert_eq!(
            [&ids[..9], &ids[ids.len() - 5..]].concat(),
            [
                PARAKEET_JA,
                NEMOTRON_JA,
                TINYASR_JA,
                PARAKEET_EN,
                NEMOTRON_EN,
                TINYASR_EN,
                XASR_ZH,
                XASR_ZH_STREAMING,
                TINYASR_ZH,
                SILERO_VAD,
                SPEAKER_CAMPPLUS,
                M2M100_418M,
                FIREFOX_TRANSLATIONS,
                SUPERTONIC_3,
            ]
        );
        for entry in ModelCatalog::entries() {
            assert!(entry.install_dir.is_empty() || is_safe_relative_install_path(&entry.install_dir), "{}", entry.install_dir);
            if let Some(archive) = &entry.archive {
                assert!(is_allowed_url(&archive.url, false), "{}", archive.url);
                assert!(is_valid_sha256(&archive.sha256) && archive.size_bytes > 0);
            }
            for file in &entry.files {
                match &file.archive_member {
                    // A member names its archive's top directory and a plain file name.
                    Some(member) => {
                        assert!(entry.archive.is_some(), "{}", file.name);
                        assert_eq!(member.rsplit('/').next(), Some(file.name.as_str()));
                        assert!(is_safe_relative_install_path(member), "{member}");
                        assert!(file.gzip.is_none(), "archive members are extracted, not gzipped: {}", file.name);
                    }
                    // A plain download is pinned to one commit or release, or to a fixed Mozilla
                    // Remote Settings attachment (GUID URL + SHA-256 + size).
                    None => {
                        assert!(is_allowed_url(&file.url, false), "{}", file.url);
                        let remote_settings = file.url.starts_with(
                            "https://firefox-settings-attachments.cdn.mozilla.net/main-workspace/translations-models/",
                        );
                        assert!(
                            file.url.contains("/resolve/") || file.url.contains("/releases/download/") || remote_settings,
                            "{}",
                            file.url
                        );
                    }
                }
                assert!(is_valid_sha256(&file.sha256), "{}", file.name);
                assert!(file.size_bytes > 0);
                assert!(is_safe_relative_install_path(&file.name), "{}", file.name);
                if let Some(gzip) = &file.gzip {
                    assert!(is_valid_sha256(&gzip.decompressed_sha256), "{}", file.name);
                    assert!(gzip.decompressed_size_bytes > 0, "{}", file.name);
                    // A gzipped download is served as `<name>.gz`.
                    assert!(file.url.ends_with(".gz"), "{}", file.url);
                }
            }
        }
        // Installed by earlier versions: the install directories and file sizes must not change,
        // or models already on disk would stop being found.
        let dirs: Vec<String> = ModelCatalog::entries_of(ComponentKind::LocalAsrModel).into_iter().map(|e| e.install_dir).collect();
        assert_eq!(
            dirs[..9],
            [
                "parakeet-tdt_ctc-0.6b-ja-int8",
                "nemotron-3.5-asr-streaming-0.6b-560ms-int8",
                "tinyasr-ja",
                "parakeet-tdt-0.6b-v3-int8",
                "nemotron-speech-streaming-en-0.6b-560ms-int8",
                "tinyasr-en-ru-uk",
                "x-asr-zh-en-punct-int8",
                "x-asr-160ms-streaming-zh-en-punct-int8",
                "tinyasr-zh",
            ]
        );
        assert_eq!(ModelCatalogEntry::parakeet_ja().total_bytes(), 655_542_604 + 28_557);
        assert_eq!(ModelCatalogEntry::parakeet_en().total_bytes(), 653_312_901 + 11_845_274 + 6_355_277 + 93_939 + 117_408);
        assert_eq!(ModelCatalogEntry::xasr_zh().total_bytes(), 161_744_450 + 11_309_084 + 2_581_422 + 58_806);
        assert_eq!(ModelCatalogEntry::nemotron_ja().total_bytes(), 657_601_403 + 14_978_075 + 9_504_438 + 131_440);
        assert_eq!(ModelCatalogEntry::nemotron_en().total_bytes(), 652_916_849 + 7_257_753 + 1_735_862 + 8_952);
        assert_eq!(ModelCatalogEntry::xasr_zh_streaming().total_bytes(), 155_278_641 + 11_309_084 + 2_581_422 + 58_806);
        // The streaming X-ASR files come out of one release archive; the offline X-ASR is fetched
        // file by file under the names the loader expects.
        assert_eq!(ModelCatalogEntry::xasr_zh_streaming().download_bytes(), 133_898_007);
        assert_eq!(ModelCatalogEntry::nemotron_ja().download_bytes(), ModelCatalogEntry::nemotron_ja().total_bytes());
        assert_eq!(ModelCatalogEntry::m2m100_418m().total_bytes(), 284_068_198 + 344_128_178 + 7_988_527);
        assert_eq!(ModelCatalogEntry::m2m100_418m().kind, ComponentKind::TranslationModel);
        let tts = ModelCatalogEntry::supertonic_3();
        assert_eq!(tts.kind, ComponentKind::TtsModel);
        assert_eq!(tts.component_id, SUPERTONIC_3);
        assert_eq!(tts.languages, ["ja", "en"]);
        assert!(!tts.languages.iter().any(|l| l == "zh"));
        assert_eq!(tts.files.len(), 7);
        assert!(tts.files.iter().all(|f| f.url.contains("cca5a0e6c96e1d2c720986bf7e75fcc81dee3ae4")));
        assert_eq!(tts.total_bytes(), 3_700_147 + 36_416_150 + 78_400_833 + 25_991_073 + 8_253 + 262_144 + 517_168);
        assert!(ModelCatalogEntry::m2m100_418m().files[0].url.contains("/onnx/encoder_model_int8.onnx"));
        assert!(ModelCatalogEntry::m2m100_418m().files[1].url.contains("/onnx/decoder_model_merged_quantized.onnx"));
        let offline = ModelCatalogEntry::xasr_zh();
        assert!(offline.files[0].url.ends_with("/encoder-epoch-99-avg-1.int8.onnx"));
        assert_eq!(offline.download_bytes(), offline.total_bytes());
        // TinyASR: `total_bytes` is the uncompressed sizes (what the loader opens), `download_bytes`
        // the sum of the gzip downloads.
        let tja = ModelCatalogEntry::tinyasr_ja();
        assert_eq!(tja.total_bytes(), 43_302_166 + 2_204_103);
        assert_eq!(tja.download_bytes(), 38_764_152 + 1_936_861);
        assert_eq!(ModelCatalogEntry::tinyasr_en().total_bytes(), 38_257_705 + 2_204_103);
        assert_eq!(ModelCatalogEntry::tinyasr_en().download_bytes(), 33_400_935 + 1_936_861);
        assert_eq!(ModelCatalogEntry::tinyasr_zh().total_bytes(), 49_852_403 + 2_204_103);
        assert_eq!(ModelCatalogEntry::tinyasr_zh().download_bytes(), 37_248_428 + 1_936_861);
    }

    #[test]
    fn every_local_language_has_an_offline_default_and_tinyasr_model_with_the_files_their_loaders_need() {
        for lang in ["ja", "en", "zh"] {
            let models = ModelCatalog::local_models_for(lang);
            assert!(!models[0].is_streaming() && !models[0].is_tinyasr(), "{lang}: standard offline first");
            assert!(models[1].is_streaming(), "{lang}: streaming second");
            assert!(models[2].is_tinyasr(), "{lang}: TinyASR third");
            assert_eq!(ModelCatalog::local_model_for(lang).unwrap().component_id, models[0].component_id);
            assert_eq!(ModelCatalog::streaming_model_for(lang).unwrap().component_id, models[1].component_id);
            assert_eq!(ModelCatalog::tinyasr_model_for(lang).unwrap().component_id, models[2].component_id);
        }
        for lang in kiku_core::LOCAL_LANGUAGES {
            let models = ModelCatalog::local_models_for(lang);
            assert!(ModelCatalog::local_model_for(lang).is_some(), "{lang}");
            assert!(ModelCatalog::tinyasr_model_for(lang).is_some(), "{lang}");
            for entry in &models {
                assert!(entry.languages.iter().any(|l| l == lang));
                let needed: &[&str] = match entry.model_type.unwrap() {
                    LocalModelType::NemoCtc | LocalModelType::SenseVoice => &["model.int8.onnx", "tokens.txt"],
                    LocalModelType::Whisper => &["encoder.int8.onnx", "decoder.int8.onnx", "tokens.txt"],
                    LocalModelType::NemoTransducer | LocalModelType::NemoStreamingTransducer | LocalModelType::NemoStreamingBpeTransducer => {
                        &["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"]
                    }
                    LocalModelType::Transducer | LocalModelType::StreamingTransducer => &["encoder.int8.onnx", "decoder.onnx", "joiner.int8.onnx", "tokens.txt"],
                    // TinyASR: one `.tzf` (its name is the language code) plus the Silero VAD v5/v6 it needs.
                    LocalModelType::TinyAsrOffline => &["silero_vad.onnx"],
                };
                for name in needed {
                    assert!(entry.file(name).is_some(), "{lang}: {name}");
                }
                if entry.is_tinyasr() {
                    // The `.tzf` file is named after the language (`ja.tzf`, `en-ru-uk.tzf`, `zh.tzf`).
                    assert!(entry.files.iter().any(|f| f.name.ends_with(".tzf")), "{lang}: a .tzf file");
                    assert!(entry.files.iter().all(|f| f.gzip.is_some()), "{lang}: every TinyASR file is gzipped");
                }
            }
        }
        let id = |e: Option<ModelCatalogEntry>| e.map(|e| e.component_id).unwrap_or_default();
        assert_eq!(id(ModelCatalog::local_model_for("ja")), PARAKEET_JA);
        assert_eq!(id(ModelCatalog::local_model_for("en")), PARAKEET_EN);
        assert_eq!(id(ModelCatalog::local_model_for("zh-CN")), XASR_ZH);
        assert_eq!(id(ModelCatalog::local_model_for("fr")), PARAKEET_EN);
        assert_eq!(id(ModelCatalog::local_model_for("ko")), SENSEVOICE_SMALL);
        assert_eq!(id(ModelCatalog::local_model_for("th")), WHISPER_SMALL);
        assert!(ModelCatalog::local_model_for("auto").is_none() && ModelCatalog::local_models_for("").is_empty());
        assert_eq!(id(ModelCatalog::streaming_model_for("ja")), NEMOTRON_JA);
        assert_eq!(id(ModelCatalog::streaming_model_for("en-US")), NEMOTRON_EN);
        assert_eq!(id(ModelCatalog::streaming_model_for("zh")), XASR_ZH_STREAMING);
        assert_eq!(id(ModelCatalog::streaming_model_for("de")), NEMOTRON_JA);
        assert!(ModelCatalog::streaming_model_for("th").is_none());
        assert_eq!(id(ModelCatalog::tinyasr_model_for("ja")), TINYASR_JA);
        assert_eq!(id(ModelCatalog::tinyasr_model_for("en")), TINYASR_EN);
        assert_eq!(id(ModelCatalog::tinyasr_model_for("zh")), TINYASR_ZH);
        assert_eq!(id(ModelCatalog::tinyasr_model_for("ru")), TINYASR_EN);
        assert_eq!(ModelCatalogEntry::parakeet_ja().model_type, Some(LocalModelType::NemoCtc));
        assert_eq!(ModelCatalogEntry::nemotron_en().model_type, Some(LocalModelType::NemoStreamingBpeTransducer));
        assert_eq!(ModelCatalogEntry::tinyasr_ja().model_type, Some(LocalModelType::TinyAsrOffline));
        assert!(ModelCatalogEntry::parakeet_en().file("bpe.vocab").is_some());
        assert!(ModelCatalogEntry::silero_vad().language.is_none() && !ModelCatalogEntry::silero_vad().is_streaming());
        // local_kind lets the UI group entries without reading model_type.
        assert_eq!(ModelCatalogEntry::parakeet_ja().local_kind(), "standard");
        assert_eq!(ModelCatalogEntry::nemotron_ja().local_kind(), "streaming");
        assert_eq!(ModelCatalogEntry::tinyasr_ja().local_kind(), "tinyasr");
        assert_eq!(ModelCatalogEntry::silero_vad().local_kind(), "");
        let keys: std::collections::HashSet<String> = ModelCatalog::entries().into_iter().map(|e| e.name_key).collect();
        assert_eq!(keys.len(), ModelCatalog::entries().len(), "every entry has its own name");
    }

    #[test]
    fn the_choice_is_honoured_when_installed_and_falls_back_to_the_other_installed_model() {
        let none = |_: &ModelCatalogEntry| false;
        let all = |_: &ModelCatalogEntry| true;
        let only = |id: &'static str| move |e: &ModelCatalogEntry| e.component_id == id;
        let run = |l: &str, s: Option<&str>, f: &dyn Fn(&ModelCatalogEntry) -> bool| ModelCatalog::resolve_local_model(l, s, f).map(|e| e.component_id);
        let is = |id: &str| Some(id.to_string());
        // No choice (old settings): the offline default.
        assert_eq!(run("ja", None, &all), is(PARAKEET_JA));
        assert_eq!(run("ja", Some(NEMOTRON_JA), &all), is(NEMOTRON_JA));
        // A choice that is not a model of the language is ignored.
        assert_eq!(ModelCatalog::chosen_local_model("ja", Some(NEMOTRON_EN)).unwrap().component_id, PARAKEET_JA);
        assert_eq!(ModelCatalog::chosen_local_model("en", Some(" Nemotron-Speech-Streaming-EN-0.6b-560ms ")).unwrap().component_id, NEMOTRON_EN);
        // The chosen model is missing: another installed one runs; none installed: none.
        assert_eq!(run("ja", None, &only(NEMOTRON_JA)), is(NEMOTRON_JA));
        assert_eq!(run("zh", Some(XASR_ZH_STREAMING), &only(XASR_ZH)), is(XASR_ZH));
        assert_eq!(run("zh", Some(XASR_ZH_STREAMING), &none), None);
        assert_eq!(run("en", None, &none), None);
        assert_eq!(run("auto", None, &all), None);
        // One multilingual model serves each of its languages and no other.
        assert_eq!(run("ko", None, &only(SENSEVOICE_SMALL)), is(SENSEVOICE_SMALL));
        assert_eq!(run("fr", None, &only(SENSEVOICE_SMALL)), None);
    }

    #[test]
    fn find_is_by_id_and_kind_filters() {
        assert_eq!(ModelCatalog::find(" Nemotron-3.5-ASR-streaming-0.6b-560ms ").unwrap().kind, ComponentKind::LocalAsrModel);
        assert_eq!(ModelCatalog::find("silero-vad").unwrap().files[0].name, "silero_vad.onnx");
        assert_eq!(ModelCatalog::find(" TinyASR-Ja ").unwrap().component_id, TINYASR_JA);
        assert!(ModelCatalog::find("whisper-huge").is_none());
        assert!(ModelCatalog::find("").is_none());
        let local: Vec<String> = ModelCatalog::entries_of(ComponentKind::LocalAsrModel).into_iter().map(|e| e.component_id).collect();
        assert_eq!(
            local[..9],
            [PARAKEET_JA, NEMOTRON_JA, TINYASR_JA, PARAKEET_EN, NEMOTRON_EN, TINYASR_EN, XASR_ZH, XASR_ZH_STREAMING, TINYASR_ZH]
        );
        assert_eq!(local.len(), 25);
    }

    #[test]
    fn paths_follow_the_documented_layout() {
        let base = Path::new("C:/app");
        let dir = model_directory(base, None);
        assert_eq!(dir, base.join("models").join("sherpa"));
        assert_eq!(model_directory(base, Some("  ")), dir);
        assert_eq!(model_directory(base, Some("D:/m")), Path::new("D:/m"));
        let catalog = ModelCatalog::new(Some(dir.clone()));
        let nemotron = ModelCatalogEntry::nemotron_ja();
        assert_eq!(
            catalog.file_path(&nemotron, &nemotron.files[3]).unwrap(),
            dir.join("nemotron-3.5-asr-streaming-0.6b-560ms-int8").join("tokens.txt")
        );
        let vad = ModelCatalogEntry::silero_vad();
        assert_eq!(
            catalog.file_path(&vad, &vad.files[0]).unwrap(),
            dir.join("silero_vad.onnx")
        );
        let spk = ModelCatalogEntry::speaker_campplus();
        assert_eq!(catalog.install_dir(&spk).unwrap(), dir.join("speaker"));
        assert!(ModelCatalog::new(None).install_dir(&vad).is_none());
    }

    #[test]
    fn installed_needs_every_file_present_and_non_empty() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = ModelCatalog::new(Some(dir.path().to_path_buf()));
        let entry = ModelCatalogEntry::nemotron_ja();
        let folder = dir.path().join(&entry.install_dir);
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx"] {
            std::fs::write(folder.join(name), b"onnx").unwrap();
        }
        assert!(!catalog.is_installed(&entry));
        std::fs::write(folder.join("tokens.txt"), b"").unwrap();
        assert!(!catalog.is_installed(&entry));
        std::fs::write(folder.join("tokens.txt"), b"<unk> 0").unwrap();
        let files = catalog.installed_files(&entry).unwrap();
        assert_eq!(files.len(), 4);
        assert_eq!(files[0], folder.join("encoder.int8.onnx"));
        assert_eq!(
            catalog.installed_file(&entry, "tokens.txt").unwrap(),
            folder.join("tokens.txt")
        );
        assert!(catalog.installed_file(&entry, "nope.txt").is_none());
    }
}
