//! The local recognizer for one language, found in the model directory's catalog layout: by
//! default the language's offline model (Japanese Parakeet TDT-CTC, English Parakeet TDT v3,
//! Chinese X-ASR), with `--local-model streaming` its streaming one (Nemotron for Japanese and
//! English, X-ASR streaming for Chinese), and with `--local-model tinyasr` its TinyASR INT4
//! Zipformer (`tinyasr-ja`, `tinyasr-en-ru-uk`, `tinyasr-zh`, ~40 MB uncompressed). A catalog
//! id (e.g. `tinyasr-ja`) still picks that exact model. With `--hotwords` the NeMo CTC model
//! decodes with `kiku-ctc` prefix beam search, the transducers with sherpa-onnx modified beam
//! search, and TinyASR with its own `set_context_phrases`. The loading itself is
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
    /// The catalog entry to load for `language` (`ja`, `en`, `zh`).
    pub(crate) fn entry(&self, language: &str) -> Result<ModelCatalogEntry, CliError> {
        let language = kiku_core::local_language(language);
        let choice = self.choice.as_deref().map(str::trim).unwrap_or("offline");
        match choice.to_ascii_lowercase().as_str() {
            "" | "offline" => return Ok(ModelCatalog::local_model_for(language)),
            "streaming" => return Ok(ModelCatalog::streaming_model_for(language)),
            "tinyasr" => return Ok(ModelCatalog::tinyasr_model_for(language)),
            _ => {}
        }
        let entry = ModelCatalog::find(choice)
            .filter(|e| e.kind == ComponentKind::LocalAsrModel)
            .ok_or_else(|| CliError::new(format!("未知的本地识别模型：{choice}（可用 offline、streaming、tinyasr 或 {}）", ids(language))))?;
        if entry.language.as_deref() != Some(language) {
            return Err(CliError::new(format!("{choice} 不是 {language} 的模型（可用 {}）。", ids(language))));
        }
        Ok(entry)
    }

    /// The model's files, by catalog name.
    pub(crate) fn files(&self, entry: &ModelCatalogEntry) -> Vec<PathBuf> {
        entry.files.iter().map(|f| self.model_dir.join(&entry.install_dir).join(&f.name)).collect()
    }
}

fn ids(language: &str) -> String {
    ModelCatalog::local_models_for(language).into_iter().map(|e| e.component_id).collect::<Vec<_>>().join("、")
}

/// Loads the local model for `language` (`ja`, `en`, `zh`). Blocking (seconds).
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
    if let Some(lines) = &lines {
        let search = if local.decoder == LocalDecoder::CtcHotwords { "CTC prefix beam search" } else { "sherpa modified beam search" };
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
}
