//! The local recognizer for one catalog model, shared by the app and the CLI:
//! * sherpa-onnx (`kiku_sherpa::build_local_recognizer`) for every sherpa-managed model, except
//!   a NeMo CTC model with hotwords, which this crate's prefix beam search decodes.
//! * `kiku-tinyasr` for the TinyASR entries (INT4 Zipformer, `.tzf` + Silero VAD v5/v6).

use crate::{HotwordCtcConfig, HotwordCtcRecognizer};
use kiku_core::LocalModelType;
use kiku_sherpa::{LocalDecoder, LocalModelSpec, LocalRecognizer, SherpaRuntime};
use kiku_speech::SpeechError;
use std::sync::Arc;

/// Loads the recognizer. Blocking (seconds).
pub fn build_local_recognizer(rt: &Arc<SherpaRuntime>, spec: &LocalModelSpec) -> Result<LocalRecognizer, SpeechError> {
    if spec.model_type == LocalModelType::TinyAsrOffline {
        return build_tinyasr_recognizer(spec);
    }
    let (LocalModelType::NemoCtc, Some(terms)) = (spec.model_type, spec.hotwords) else {
        return kiku_sherpa::build_local_recognizer(rt, spec);
    };
    // ort + prefix beam search on the same onnxruntime sherpa-onnx loaded. sherpa's own CTC
    // recognizer is not created, so the model is resident once.
    let onnxruntime = rt
        .onnxruntime_path()
        .ok_or_else(|| SpeechError::new("onnxruntime_load_failed", "语音识别运行库目录中没有 onnxruntime。"))?
        .to_path_buf();
    let mut cfg = HotwordCtcConfig::new((spec.file)("model.int8.onnx")?, (spec.file)("tokens.txt")?, onnxruntime, spec.num_threads.max(1));
    if let Some(score) = spec.hotword_score {
        cfg.hotword_score = score;
    }
    let recognizer = HotwordCtcRecognizer::new(&cfg)?;
    let sequences = recognizer.set_hotwords(terms);
    Ok(LocalRecognizer {
        transcriber: Arc::new(recognizer),
        decoder: LocalDecoder::CtcHotwords,
        sequences,
        hotword_score: cfg.hotword_score,
    })
}

/// Loads a TinyASR entry (`.tzf` + Silero VAD v5/v6, both already on disk) through the
/// `kiku-tinyasr` crate, with hotwords applied via TinyASR's context biasing.
fn build_tinyasr_recognizer(spec: &LocalModelSpec) -> Result<LocalRecognizer, SpeechError> {
    let hotwords = spec.hotwords.map(|h| h.to_vec());
    // The `.tzf` is named after the pack (`fr-de.tzf`), so it is found beside the pack's VAD.
    let vad = (spec.file)("silero_vad.onnx")?;
    let dir = vad.parent().unwrap_or(std::path::Path::new(""));
    let tzf = kiku_tinyasr::find_tzf(dir).ok_or_else(|| SpeechError::new("model_not_found", "TinyASR 模型缺少 .tzf 文件。"))?;
    let paths = kiku_tinyasr::TinyasrPaths { tzf, vad };
    let tinyasr_spec = kiku_tinyasr::TinyasrSpec {
        model_type: spec.model_type,
        paths,
        // One thread for TinyASR: its worker pool waits by spinning, so extra threads cost CPU
        // between the tiny decode steps while live captions stay as fast (measured on zh/ja/en).
        num_threads: 1,
        language: kiku_core::language_tag(spec.language),
        hotword_score: spec.hotword_score,
        hotwords: hotwords.clone(),
    };
    let recognizer = kiku_tinyasr::TinyasrRecognizer::load(&tinyasr_spec)?;
    let sequences = hotwords.as_ref().map_or(0, Vec::len);
    let hotword_score = spec.hotword_score.unwrap_or(kiku_tinyasr::DEFAULT_HOTWORD_SCORE);
    Ok(LocalRecognizer {
        transcriber: Arc::new(recognizer),
        decoder: LocalDecoder::TinyAsr { hotwords: hotwords.is_some() },
        sequences,
        hotword_score,
    })
}
