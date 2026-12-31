//! The local recognizer for one language, found in the model directory's catalog layout: by
//! default the language's first offline model (Japanese Parakeet TDT-CTC, English and other
//! European languages Parakeet TDT v3, Chinese X-ASR, Korean and Cantonese SenseVoice, Whisper
//! small elsewhere), with `--local-model streaming` its streaming one (Nemotron, or X-ASR
//! streaming for Chinese), and with `--local-model tinyasr` its TinyASR INT4 Zipformer pack
//! (~40 MB uncompressed). A catalog id (e.g. `tinyasr-ja`, `whisper-small`, `sensevoice-small`)
//! picks that exact model. With `--hotwords` the NeMo CTC model
//! decodes with `kiku-ctc` prefix beam search, the transducers with sherpa-onnx modified beam
//! search, and TinyASR with its own `set_context_phrases`; Whisper and SenseVoice decode
//! greedily and ignore hotwords. The loading itself is
//! `kiku_ctc::build_local_recognizer`, shared with the app.
//! Lines of the hotword file are `hotword`, optionally with a ` :score` suffix; the old two-part
//! form (`hotword<TAB>replacement`, `hotword = replacement`) imports the replacement value as the
//! term. Results are never rewritten: a term only biases decoding.

use crate::config::num_threads;
use crate::error::CliError;
use kiku_components::{ComponentKind, ModelCatalog, ModelCatalogEntry};
use kiku_core::hotwords::import_term;
use kiku_ctc::build_local_recognizer;
use kiku_sherpa::{LocalDecoder, LocalModelSpec, SherpaRuntime};
use kiku_speech::{OfflineTranscriber, SpeechError};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `--hotwords` / `--hotword-score`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LocalHotwords {
    pub file: Option<PathBuf>,
    /// `None`: the decoder's default (1.5).
    pub score: Option<f32>,
}

/// Where the local models are (the model directory, catalog layout) and which one to use.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LocalModels {
    pub model_dir: PathBuf,
    /// `--local-model`: `offline`, `streaming` or a catalog id; `None` is the offline model.
    pub choice: Option<String>,
}

impl LocalModels {
    /// The catalog entry to load for `language`, one of [`kiku_core::LOCAL_LANGUAGES`].
    pub(crate) fn entry(&self, language: &str) -> Result<ModelCatalogEntry, CliError> {
        let language = local_language(language)?;
        let choice = self.choice.as_deref().map(str::trim).unwrap_or("offline");
        let kind = choice.to_ascii_lowercase();
        let found = match kind.as_str() {
            "" | "offline" => Some(ModelCatalog::local_model_for(language)),
            "streaming" => Some(ModelCatalog::streaming_model_for(language)),
            "tinyasr" => Some(ModelCatalog::tinyasr_model_for(language)),
            _ => None,
        };
        if let Some(found) = found {
            return found.ok_or_else(|| CliError::new(format!("{language} 没有 {kind} 模型（可用 {}）。", ids(language))));
        }
        let entry = ModelCatalog::find(choice)
            .filter(|e| e.kind == ComponentKind::LocalAsrModel)
            .ok_or_else(|| CliError::new(format!("未知的本地识别模型：{choice}（可用 offline、streaming、tinyasr 或 {}）", ids(language))))?;
        if !entry.serves(language) {
            return Err(CliError::new(format!("{choice} 不是 {language} 的模型（可用 {}）。", ids(language))));
        }
        Ok(entry)
    }

    /// Takes over the model the app chose for `language`. As in the app, a choice that is not
    /// installed gives way to another installed model of the language.
    pub(crate) fn follow_app_choice(&mut self, language: &str, chosen: Option<&str>) {
        let Some(chosen) = chosen else { return };
        let installed = |e: &ModelCatalogEntry| self.files(e).iter().all(|f| f.is_file());
        self.choice = ModelCatalog::resolve_local_model(language, Some(chosen), installed)
            .or_else(|| ModelCatalog::chosen_local_model(language, Some(chosen)))
            .map(|e| e.component_id);
    }

    /// The model's files, by catalog name.
    pub(crate) fn files(&self, entry: &ModelCatalogEntry) -> Vec<PathBuf> {
        entry.files.iter().map(|f| self.model_dir.join(&entry.install_dir).join(&f.name)).collect()
    }
}

/// The supported caption language `language` names; anything else is refused.
pub(crate) fn local_language(language: &str) -> Result<&'static str, CliError> {
    kiku_core::local_language(language).ok_or_else(|| {
        let all = kiku_core::LOCAL_LANGUAGES.join("、");
        if language.trim().is_empty() {
            CliError::new(format!("没有选择本地识别语言，请用 --language 指定（可用 {all}）。"))
        } else {
            CliError::new(format!("本地识别不支持语言 {language}，请用 --language 指定（可用 {all}）。"))
        }
    })
}

fn ids(language: &str) -> String {
    ModelCatalog::local_models_for(language).into_iter().map(|e| e.component_id).collect::<Vec<_>>().join("、")
}

/// Loads the local model for `language`. Blocking (seconds).
pub(crate) fn local_transcriber(
    runtime: &Arc<SherpaRuntime>,
    models: &LocalModels,
    language: &str,
    hotwords: &LocalHotwords,
) -> Result<Arc<dyn OfflineTranscriber>, CliError> {
    let entry = models.entry(language)?;
    let model_type = entry.model_type.ok_or_else(|| CliError::new(format!("{} 不是识别模型。", entry.component_id)))?;
    let dir = models.model_dir.join(&entry.install_dir);
    let file = |name: &str| Ok::<_, SpeechError>(dir.join(name));
    let lines = hotwords.file.as_deref().map(read_hotwords).transpose()?;
    let local = build_local_recognizer(
        runtime,
        &LocalModelSpec {
            model_type,
            file: &file,
            bpe_vocab: entry.file("bpe.vocab").map(|f| dir.join(&f.name)),
            num_threads: num_threads() as usize,
            language,
            hotwords: lines.as_deref(),
            hotword_score: hotwords.score,
        },
    )?;
    if lines.is_some() && !model_type.supports_hotwords() {
        eprintln!("hotwords ignored: {} does not support hotword decoding ({:?})", entry.component_id, local.decoder);
    } else if let Some(lines) = &lines {
        let search = match local.decoder {
            LocalDecoder::CtcHotwords => "CTC prefix beam search",
            LocalDecoder::TinyAsr { .. } => "TinyASR context phrases",
            _ => "sherpa modified beam search",
        };
        eprintln!(
            "hotwords {} terms -> {} token sequences ({:?}, {search}, score {})",
            lines.len(),
            local.sequences,
            local.decoder,
            local.hotword_score
        );
    }
    Ok(local.transcriber)
}

/// The terms of a hotword file, with any score suffix. A line in the old two-part form imports
/// its replacement value (`ジェミニ = Gemini` imports `Gemini`).
fn read_hotwords(file: &Path) -> Result<Vec<String>, CliError> {
    let text = std::fs::read_to_string(file).map_err(|e| CliError::new(format!("无法读取热词文件 {}：{e}", file.display())))?;
    Ok(text.lines().filter_map(import_term).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotword_file_skips_comments_blanks_and_bom_and_imports_old_two_part_lines() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("h.txt");
        std::fs::write(&p, "\u{feff}施策\n\n# note\n GitHub :2.5 \nジェミニ :2\tGemini\nクロード = Claude\n").unwrap();
        assert_eq!(read_hotwords(&p).unwrap(), vec!["施策", "GitHub :2.5", "Gemini", "Claude"]);
        assert!(read_hotwords(&dir.path().join("none.txt")).is_err());
    }

    #[test]
    fn the_offline_model_is_the_default_and_streaming_or_an_id_picks_another() {
        let models = |choice: Option<&str>| LocalModels { model_dir: PathBuf::from("M"), choice: choice.map(String::from) };
        let id = |choice: Option<&str>, language: &str| models(choice).entry(language).map(|e| e.component_id);
        assert_eq!(id(None, "ja").unwrap(), kiku_components::PARAKEET_JA);
        assert_eq!(id(Some("offline"), "en").unwrap(), kiku_components::PARAKEET_EN);
        assert_eq!(id(None, "zh").unwrap(), kiku_components::XASR_ZH);
        assert_eq!(id(Some("Streaming"), "ja").unwrap(), kiku_components::NEMOTRON_JA);
        assert_eq!(id(Some("streaming"), "en").unwrap(), kiku_components::NEMOTRON_EN);
        assert_eq!(id(Some("streaming"), "zh").unwrap(), kiku_components::XASR_ZH_STREAMING);
        assert_eq!(id(Some("tinyasr"), "ja").unwrap(), kiku_components::TINYASR_JA);
        assert_eq!(id(Some("TINYASR"), "en").unwrap(), kiku_components::TINYASR_EN);
        assert_eq!(id(Some("tinyasr"), "zh").unwrap(), kiku_components::TINYASR_ZH);
        assert_eq!(id(Some("tinyasr-ja"), "ja").unwrap(), kiku_components::TINYASR_JA);
        assert_eq!(id(Some("x-asr-zh-en-streaming-160ms"), "zh").unwrap(), kiku_components::XASR_ZH_STREAMING);
        assert!(id(Some("x-asr-zh-en"), "ja").is_err(), "another language's model");
        assert!(id(Some("silero-vad"), "ja").is_err());
        let ja = models(None).entry("ja").unwrap();
        assert_eq!(ja.model_type, Some(kiku_components::LocalModelType::NemoCtc));
        assert_eq!(models(None).files(&ja), [Path::new("M").join("parakeet-tdt_ctc-0.6b-ja-int8").join("model.int8.onnx"), Path::new("M").join("parakeet-tdt_ctc-0.6b-ja-int8").join("tokens.txt")]);
        let zh = models(Some("streaming")).entry("zh").unwrap();
        assert_eq!(zh.install_dir, "x-asr-160ms-streaming-zh-en-punct-int8");
        let en = models(Some("streaming")).entry("en").unwrap();
        assert_eq!(en.model_type, Some(kiku_components::LocalModelType::NemoStreamingBpeTransducer));
    }

    #[test]
    fn multilingual_models_load_for_each_language_they_serve() {
        let id = |choice: Option<&str>, language: &str| {
            LocalModels { model_dir: PathBuf::from("M"), choice: choice.map(String::from) }.entry(language).map(|e| e.component_id)
        };
        for language in ["ja", "en", "zh", "fr", "th"] {
            assert_eq!(id(Some("whisper-small"), language).unwrap(), kiku_components::WHISPER_SMALL);
        }
        assert!(id(Some("whisper-small"), "yue").is_err());
        assert_eq!(id(Some("whisper-turbo"), "yue").unwrap(), kiku_components::WHISPER_TURBO);
        assert_eq!(id(Some("sensevoice-small"), "ko").unwrap(), kiku_components::SENSEVOICE_SMALL);
        assert!(id(Some("sensevoice-small"), "fr").is_err());
        assert_eq!(id(None, "fr").unwrap(), kiku_components::PARAKEET_EN);
        assert_eq!(id(Some("streaming"), "de").unwrap(), kiku_components::NEMOTRON_JA);
        assert_eq!(id(Some("tinyasr"), "de").unwrap(), "tinyasr-fr-de");
        assert!(id(Some("streaming"), "th").is_err(), "no streaming model serves Thai");
        for unknown in ["auto", "", "sw"] {
            assert!(id(None, unknown).is_err(), "{unknown:?} is not Japanese");
        }
    }

    #[test]
    fn the_app_choice_gives_way_to_an_installed_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut models = LocalModels { model_dir: dir.path().into(), choice: None };
        models.follow_app_choice("ko", None);
        assert_eq!(models.choice, None);
        models.follow_app_choice("ko", Some("whisper-base"));
        assert_eq!(models.choice.as_deref(), Some("whisper-base"), "nothing installed: the choice reports it");
        let tiny = ModelCatalog::find("tinyasr-ko").unwrap();
        std::fs::create_dir_all(dir.path().join(&tiny.install_dir)).unwrap();
        for f in models.files(&tiny) {
            std::fs::write(f, b"x").unwrap();
        }
        models.follow_app_choice("ko", Some("whisper-base"));
        assert_eq!(models.choice.as_deref(), Some("tinyasr-ko"));
    }
}

#[cfg(test)]
#[path = "real_decode.rs"]
mod real_decode;
