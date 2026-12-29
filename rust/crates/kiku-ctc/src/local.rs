//! The local recognizer for one catalog model, shared by the app and the CLI: sherpa-onnx
//! (`kiku_sherpa::build_local_recognizer`) for every model, except a NeMo CTC model with hotwords,
//! which this crate's prefix beam search decodes.

use crate::{HotwordCtcConfig, HotwordCtcRecognizer};
use kiku_core::LocalModelType;
use kiku_sherpa::{LocalDecoder, LocalModelSpec, LocalRecognizer, SherpaRuntime};
use kiku_speech::SpeechError;
use std::sync::Arc;

/// Loads the recognizer. Blocking (seconds).
pub fn build_local_recognizer(rt: &Arc<SherpaRuntime>, spec: &LocalModelSpec) -> Result<LocalRecognizer, SpeechError> {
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
