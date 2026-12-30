//! The local recognizer for one catalog model, shared by the app and the CLI (through
//! `kiku_ctc::build_local_recognizer`, which adds hotword decoding for NeMo CTC).

use crate::{CtcModelConfig, CtcRecognizer, HotwordSpelling, OfflineModel, OfflineModelConfig, OfflineRecognizer, OnlineModelConfig, OnlineRecognizer, SherpaRuntime};
use kiku_core::LocalModelType;
use kiku_speech::{OfflineTranscriber, SpeechError};
use std::path::PathBuf;
use std::sync::Arc;

/// What to load. File names are the catalog's (`encoder.int8.onnx`, `tokens.txt`, …).
pub struct LocalModelSpec<'a> {
    pub model_type: LocalModelType,
    /// Path of one file of the model, by catalog file name.
    pub file: &'a dyn Fn(&str) -> Result<PathBuf, SpeechError>,
    /// The model's `bpe.vocab`, when the catalog lists one.
    pub bpe_vocab: Option<PathBuf>,
    pub num_threads: usize,
    /// Recognition language (`ja`, `en-US`, ...): a streaming multilingual model is told it.
    pub language: &'a str,
    /// `Some`: decode with these hotwords. `None`: greedy, no hotword decoding.
    pub hotwords: Option<&'a [String]>,
    /// Boost per hotword token; `None` keeps the decoder's default.
    pub hotword_score: Option<f32>,
}

/// Which decoder was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalDecoder {
    /// sherpa-onnx greedy NeMo CTC.
    CtcGreedy,
    /// `kiku-ctc`: ort + CTC prefix beam search with hotword biasing.
    CtcHotwords,
    /// Whole-buffer transducer: greedy, or modified beam search when `hotwords`.
    Transducer { hotwords: bool },
    /// Streaming transducer: greedy, or modified beam search when `hotwords`.
    Streaming { hotwords: bool },
    /// TinyASR (INT4 Zipformer, `kiku-tinyasr`): full-context pass; `hotwords` means
    /// `set_context_phrases` is applied before each decode.
    TinyAsr { hotwords: bool },
}

pub struct LocalRecognizer {
    pub transcriber: Arc<dyn OfflineTranscriber>,
    pub decoder: LocalDecoder,
    /// Token sequences the hotwords encoded to (0 without hotwords).
    pub sequences: usize,
    /// The boost the hotword decoder uses (meaningful only with hotwords).
    pub hotword_score: f32,
}

/// Loads the recognizer. Blocking (seconds). A NeMo CTC model is always greedy here (sherpa-onnx
/// 2.0.4 has no hotwords for offline CTC); `kiku_ctc::build_local_recognizer` decodes its hotwords.
pub fn build_local_recognizer(rt: &Arc<SherpaRuntime>, spec: &LocalModelSpec) -> Result<LocalRecognizer, SpeechError> {
    let file = spec.file;
    let threads = spec.num_threads.max(1) as i32;
    if spec.model_type == LocalModelType::NemoCtc {
        let cfg = CtcModelConfig { model: file("model.int8.onnx")?, tokens: file("tokens.txt")?, num_threads: threads };
        return Ok(LocalRecognizer {
            transcriber: Arc::new(CtcRecognizer::new(rt, &cfg)?),
            decoder: LocalDecoder::CtcGreedy,
            sequences: 0,
            hotword_score: crate::DEFAULT_HOTWORD_SCORE,
        });
    }
    if spec.model_type.is_streaming() {
        let mut cfg = online_model(spec.model_type, file, spec.language, threads)?;
        cfg.hotwords = spec.hotwords.is_some();
        if let Some(score) = spec.hotword_score {
            cfg.hotword_score = score;
        }
        let recognizer = OnlineRecognizer::new(rt, &cfg)?;
        let sequences = spec.hotwords.map_or(0, |terms| recognizer.set_hotwords(terms));
        return Ok(LocalRecognizer {
            transcriber: Arc::new(recognizer),
            decoder: LocalDecoder::Streaming { hotwords: cfg.hotwords },
            sequences,
            hotword_score: cfg.hotword_score,
        });
    }
    let mut cfg = OfflineModelConfig::new(offline_model(spec.model_type, file)?, file("tokens.txt")?, threads);
    cfg.hotwords = spec.hotwords.is_some();
    cfg.bpe_vocab = spec.bpe_vocab.clone();
    if let Some(score) = spec.hotword_score {
        cfg.hotword_score = score;
    }
    let recognizer = OfflineRecognizer::new(rt, &cfg)?;
    let sequences = spec.hotwords.map_or(0, |terms| recognizer.set_hotwords(terms));
    Ok(LocalRecognizer {
        transcriber: Arc::new(recognizer),
        decoder: LocalDecoder::Transducer { hotwords: cfg.hotwords },
        sequences,
        hotword_score: cfg.hotword_score,
    })
}

/// Default hotword score of the English Nemotron (the others use [`crate::DEFAULT_HOTWORD_SCORE`]).
pub const ENGLISH_HOTWORD_SCORE: f32 = 1.0;

/// The streaming model config for a catalog model type (greedy; the caller turns hotwords on).
pub fn online_model(
    model_type: LocalModelType,
    file: &dyn Fn(&str) -> Result<PathBuf, SpeechError>,
    language: &str,
    num_threads: i32,
) -> Result<OnlineModelConfig, SpeechError> {
    // Nemotron (NeMo) ships an int8 decoder; an icefall Zipformer an fp32 one.
    let (decoder, spelling) = match model_type {
        // Multilingual: told the language per stream; its pieces carry no word marker, so
        // hotwords go character by character.
        LocalModelType::NemoStreamingTransducer => ("decoder.int8.onnx", HotwordSpelling::Characters),
        // English only, SentencePiece BPE without a bpe.vocab: hotwords are cut by the merges.
        LocalModelType::NemoStreamingBpeTransducer => ("decoder.int8.onnx", HotwordSpelling::BpeMerges),
        // No language option; hotwords cut into its word-marked pieces.
        LocalModelType::StreamingTransducer => ("decoder.onnx", HotwordSpelling::Pieces),
        _ => return Err(SpeechError::new("model_not_found", "这不是流式模型。")),
    };
    let mut cfg = OnlineModelConfig::new(
        file("encoder.int8.onnx")?,
        file(decoder)?,
        file("joiner.int8.onnx")?,
        file("tokens.txt")?,
        num_threads,
    );
    cfg.hotword_spelling = spelling;
    if spelling == HotwordSpelling::BpeMerges {
        // Multi-word English terms ("Astronaut Group") can hold the beam and drop the rest of a
        // segment at 1.5 (sherpa-onnx 2.0.4 has no fallback for a hotword whose tail does not
        // match); 1.0 kept recall at 24/24 without it (asr-bench/streaming/REPORT.md).
        cfg.hotword_score = ENGLISH_HOTWORD_SCORE;
    }
    if model_type == LocalModelType::NemoStreamingTransducer {
        cfg.language = Some(kiku_core::language_tag(language));
    }
    Ok(cfg)
}

/// The sherpa-onnx files of a whole-buffer transducer model, by catalog file name.
pub fn offline_model(model_type: LocalModelType, file: &dyn Fn(&str) -> Result<PathBuf, SpeechError>) -> Result<OfflineModel, SpeechError> {
    Ok(match model_type {
        LocalModelType::NemoTransducer => OfflineModel::NemoTransducer {
            encoder: file("encoder.int8.onnx")?,
            decoder: file("decoder.int8.onnx")?,
            joiner: file("joiner.int8.onnx")?,
        },
        LocalModelType::Transducer => OfflineModel::Transducer {
            encoder: file("encoder.int8.onnx")?,
            decoder: file("decoder.onnx")?,
            joiner: file("joiner.int8.onnx")?,
        },
        LocalModelType::NemoCtc => {
            return Err(SpeechError::new("model_not_found", "NeMo CTC 模型不是 sherpa-onnx 离线转写器模型。"));
        }
        LocalModelType::NemoStreamingTransducer
        | LocalModelType::StreamingTransducer
        | LocalModelType::NemoStreamingBpeTransducer => {
            return Err(SpeechError::new("model_not_found", "流式模型不是 sherpa-onnx 离线模型。"));
        }
        LocalModelType::TinyAsrOffline => {
            // Routed through `kiku-tinyasr` from the dispatcher; sherpa-onnx does not load it.
            return Err(SpeechError::new("model_not_found", "TinyASR 模型不走 sherpa-onnx。"));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn transducer_files_follow_the_catalog_names() {
        let file = |name: &str| Ok(Path::new("M").join(name));
        let OfflineModel::Transducer { encoder, decoder, joiner } = offline_model(LocalModelType::Transducer, &file).unwrap() else {
            panic!("transducer");
        };
        assert_eq!([encoder, decoder, joiner], ["encoder.int8.onnx", "decoder.onnx", "joiner.int8.onnx"].map(|n| Path::new("M").join(n)));
        assert!(offline_model(LocalModelType::StreamingTransducer, &file).is_err());
        assert!(offline_model(LocalModelType::NemoCtc, &file).is_err());
    }

    #[test]
    fn streaming_models_differ_in_decoder_file_language_and_hotword_spelling() {
        let file = |name: &str| Ok(Path::new("M").join(name));
        let nemotron = online_model(LocalModelType::NemoStreamingTransducer, &file, "ja", 4).unwrap();
        assert_eq!(nemotron.decoder, Path::new("M").join("decoder.int8.onnx"));
        assert_eq!(nemotron.language.as_deref(), Some("ja"));
        assert_eq!(nemotron.hotword_spelling, HotwordSpelling::Characters);
        let xasr = online_model(LocalModelType::StreamingTransducer, &file, "zh", 4).unwrap();
        assert_eq!(xasr.decoder, Path::new("M").join("decoder.onnx"));
        assert_eq!(xasr.language, None);
        assert_eq!(xasr.hotword_spelling, HotwordSpelling::Pieces);
        assert!(!xasr.hotwords);
        let english = online_model(LocalModelType::NemoStreamingBpeTransducer, &file, "en", 4).unwrap();
        assert_eq!(english.decoder, Path::new("M").join("decoder.int8.onnx"));
        assert_eq!(english.language, None, "the English Nemotron has no language option");
        assert_eq!(english.hotword_spelling, HotwordSpelling::BpeMerges);
        assert_eq!((english.hotword_score, nemotron.hotword_score), (ENGLISH_HOTWORD_SCORE, crate::DEFAULT_HOTWORD_SCORE));
        assert!(online_model(LocalModelType::Transducer, &file, "zh", 4).is_err());
        assert!(online_model(LocalModelType::NemoCtc, &file, "ja", 4).is_err());
    }
}
