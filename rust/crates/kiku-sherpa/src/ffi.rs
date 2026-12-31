//! Hand-written declarations for the part of the sherpa-onnx C API this crate uses, copied
//! field-for-field from `sherpa-onnx/c-api/c-api.h` of [`crate::SHERPA_ONNX_VERSION`].
//!
//! The config structs are passed by pointer, so their layout must match the header exactly even
//! for the many fields we never set: every config is zero-initialised (`zeroed`) and only the
//! fields we need are filled in. NULL strings and zero numbers mean "use the default" in the C API.
//! `tests::layout_matches_c_header` pins the sizes measured with the real header.

#![allow(non_camel_case_types, dead_code)]

use libloading::Library;
use std::ffi::{c_char, c_float};

pub type cstr = *const c_char;

// ---------------------------------------------------------------- common

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FeatureConfig {
    pub sample_rate: i32,
    pub feature_dim: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KaldiModelConfig {
    pub model_dir: cstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HomophoneReplacerConfig {
    pub dict_dir: cstr,
    pub lexicon: cstr,
    pub rule_fsts: cstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineCtcFstDecoderConfig {
    pub graph: cstr,
    pub max_active: i32,
}

// ---------------------------------------------------------------- offline recognizer

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineTransducerModelConfig {
    pub encoder: cstr,
    pub decoder: cstr,
    pub joiner: cstr,
}

/// Shared shape of every `{ const char *model; }` model config.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SingleModelConfig {
    pub model: cstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineWhisperModelConfig {
    pub encoder: cstr,
    pub decoder: cstr,
    pub language: cstr,
    pub task: cstr,
    pub tail_paddings: i32,
    pub enable_token_timestamps: i32,
    pub enable_segment_timestamps: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineCanaryModelConfig {
    pub encoder: cstr,
    pub decoder: cstr,
    pub src_lang: cstr,
    pub tgt_lang: cstr,
    pub use_pnc: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineCohereTranscribeModelConfig {
    pub encoder: cstr,
    pub decoder: cstr,
    pub language: cstr,
    pub use_punct: i32,
    pub use_itn: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineFireRedAsrModelConfig {
    pub encoder: cstr,
    pub decoder: cstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineMoonshineModelConfig {
    pub preprocessor: cstr,
    pub encoder: cstr,
    pub uncached_decoder: cstr,
    pub cached_decoder: cstr,
    pub merged_decoder: cstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineLMConfig {
    pub model: cstr,
    pub scale: c_float,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineSenseVoiceModelConfig {
    pub model: cstr,
    pub language: cstr,
    pub use_itn: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineFunASRNanoModelConfig {
    pub encoder_adaptor: cstr,
    pub llm: cstr,
    pub embedding: cstr,
    pub tokenizer: cstr,
    pub system_prompt: cstr,
    pub user_prompt: cstr,
    pub max_new_tokens: i32,
    pub temperature: c_float,
    pub top_p: c_float,
    pub seed: i32,
    pub language: cstr,
    pub itn: i32,
    pub hotwords: cstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineQwen3ASRModelConfig {
    pub conv_frontend: cstr,
    pub encoder: cstr,
    pub decoder: cstr,
    pub tokenizer: cstr,
    pub max_total_len: i32,
    pub max_new_tokens: i32,
    pub temperature: c_float,
    pub top_p: c_float,
    pub seed: i32,
    pub hotwords: cstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineModelConfig {
    pub transducer: OfflineTransducerModelConfig,
    pub paraformer: SingleModelConfig,
    pub nemo_ctc: SingleModelConfig,
    pub whisper: OfflineWhisperModelConfig,
    pub tdnn: SingleModelConfig,

    pub tokens: cstr,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: cstr,
    pub model_type: cstr,
    pub modeling_unit: cstr,
    pub bpe_vocab: cstr,
    pub telespeech_ctc: cstr,
    pub sense_voice: OfflineSenseVoiceModelConfig,
    pub moonshine: OfflineMoonshineModelConfig,
    pub fire_red_asr: OfflineFireRedAsrModelConfig,
    pub dolphin: SingleModelConfig,
    pub zipformer_ctc: SingleModelConfig,
    pub canary: OfflineCanaryModelConfig,
    pub wenet_ctc: SingleModelConfig,
    pub omnilingual: SingleModelConfig,
    pub medasr: SingleModelConfig,
    pub funasr_nano: OfflineFunASRNanoModelConfig,
    pub fire_red_asr_ctc: SingleModelConfig,
    pub qwen3_asr: OfflineQwen3ASRModelConfig,
    pub cohere_transcribe: OfflineCohereTranscribeModelConfig,
    pub w2v_bert_ctc: SingleModelConfig,
    pub kaldi: KaldiModelConfig,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineRecognizerConfig {
    pub feat_config: FeatureConfig,
    pub model_config: OfflineModelConfig,
    pub lm_config: OfflineLMConfig,

    pub decoding_method: cstr,
    pub max_active_paths: i32,

    pub hotwords_file: cstr,

    pub hotwords_score: c_float,
    pub rule_fsts: cstr,
    pub rule_fars: cstr,
    pub blank_penalty: c_float,

    pub hr: HomophoneReplacerConfig,

    pub ctc_fst_decoder_config: OfflineCtcFstDecoderConfig,
}

#[repr(C)]
pub struct OfflineRecognizerResult {
    pub text: cstr,
    pub timestamps: *mut c_float,
    pub count: i32,
    pub tokens: cstr,
    pub tokens_arr: *const cstr,
    pub json: cstr,
    pub lang: cstr,
    pub emotion: cstr,
    pub event: cstr,
    pub durations: *mut c_float,
    pub ys_log_probs: *mut c_float,
    pub segment_timestamps: *const c_float,
    pub segment_durations: *const c_float,
    pub segment_texts: cstr,
    pub segment_texts_arr: *const cstr,
    pub segment_count: i32,
}

/// Opaque handles.
#[repr(C)]
pub struct OfflineRecognizer {
    _p: [u8; 0],
}
#[repr(C)]
pub struct OfflineStream {
    _p: [u8; 0],
}
#[repr(C)]
pub struct OnlineStream {
    _p: [u8; 0],
}
#[repr(C)]
pub struct VoiceActivityDetector {
    _p: [u8; 0],
}
#[repr(C)]
pub struct SpeakerEmbeddingExtractor {
    _p: [u8; 0],
}

// ---------------------------------------------------------------- online (streaming) recognizer

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OnlineParaformerModelConfig {
    pub encoder: cstr,
    pub decoder: cstr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OnlineModelConfig {
    /// `SherpaOnnxOnlineTransducerModelConfig` (same layout as the offline one).
    pub transducer: OfflineTransducerModelConfig,
    pub paraformer: OnlineParaformerModelConfig,
    pub zipformer2_ctc: SingleModelConfig,
    pub tokens: cstr,
    pub num_threads: i32,
    pub provider: cstr,
    pub debug: i32,
    pub model_type: cstr,
    pub modeling_unit: cstr,
    pub bpe_vocab: cstr,
    pub tokens_buf: cstr,
    pub tokens_buf_size: i32,
    pub nemo_ctc: SingleModelConfig,
    pub t_one_ctc: SingleModelConfig,
    pub kaldi: KaldiModelConfig,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OnlineRecognizerConfig {
    pub feat_config: FeatureConfig,
    pub model_config: OnlineModelConfig,
    pub decoding_method: cstr,
    pub max_active_paths: i32,
    pub enable_endpoint: i32,
    pub rule1_min_trailing_silence: c_float,
    pub rule2_min_trailing_silence: c_float,
    pub rule3_min_utterance_length: c_float,
    pub hotwords_file: cstr,
    pub hotwords_score: c_float,
    /// `SherpaOnnxOnlineCtcFstDecoderConfig` (same layout as the offline one).
    pub ctc_fst_decoder_config: OfflineCtcFstDecoderConfig,
    pub rule_fsts: cstr,
    pub rule_fars: cstr,
    pub blank_penalty: c_float,
    pub hotwords_buf: cstr,
    pub hotwords_buf_size: i32,
    pub hr: HomophoneReplacerConfig,
}

#[repr(C)]
pub struct OnlineRecognizerResult {
    pub text: cstr,
    pub tokens: cstr,
    pub tokens_arr: *const cstr,
    pub timestamps: *mut c_float,
    pub count: i32,
    pub json: cstr,
}

#[repr(C)]
pub struct OnlineRecognizer {
    _p: [u8; 0],
}

// ---------------------------------------------------------------- VAD

/// `SherpaOnnxSileroVadModelConfig` and `SherpaOnnxTenVadModelConfig` (identical layout).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SileroVadModelConfig {
    pub model: cstr,
    pub threshold: c_float,
    pub min_silence_duration: c_float,
    pub min_speech_duration: c_float,
    pub window_size: i32,
    pub max_speech_duration: c_float,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VadModelConfig {
    pub silero_vad: SileroVadModelConfig,
    pub sample_rate: i32,
    pub num_threads: i32,
    pub provider: cstr,
    pub debug: i32,
    pub ten_vad: SileroVadModelConfig,
}

#[repr(C)]
pub struct SpeechSegment {
    pub start: i64,
    pub samples: *mut c_float,
    pub n: i32,
}

// ---------------------------------------------------------------- speaker embedding

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SpeakerEmbeddingExtractorConfig {
    pub model: cstr,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: cstr,
}

// ---------------------------------------------------------------- function table

macro_rules! api {
    ($($field:ident = $sym:literal : fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// Function pointers resolved from the loaded library. Valid as long as the `Library`
        /// they came from is alive (both live in [`crate::SherpaRuntime`]).
        pub struct Api {
            $(pub $field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Api {
            /// Resolves every symbol, or names the first missing one.
            ///
            /// # Safety
            /// The declared signatures must match the library's (pinned by the version check).
            pub unsafe fn resolve(lib: &Library) -> Result<Self, String> {
                Ok(Self {
                    $($field: unsafe {
                        *lib.get::<unsafe extern "C" fn($($arg),*) $(-> $ret)?>(concat!($sym, "\0").as_bytes())
                            .map_err(|e| format!("{}: {e}", $sym))?
                    },)*
                })
            }
        }
    };
}

api! {
    get_version_str = "SherpaOnnxGetVersionStr": fn() -> cstr;
    get_onnxruntime_version_str = "SherpaOnnxGetOnnxruntimeVersionStr": fn() -> cstr;

    create_offline_recognizer = "SherpaOnnxCreateOfflineRecognizer":
        fn(*const OfflineRecognizerConfig) -> *const OfflineRecognizer;
    destroy_offline_recognizer = "SherpaOnnxDestroyOfflineRecognizer": fn(*const OfflineRecognizer);
    create_offline_stream = "SherpaOnnxCreateOfflineStream": fn(*const OfflineRecognizer) -> *const OfflineStream;
    create_offline_stream_with_hotwords = "SherpaOnnxCreateOfflineStreamWithHotwords":
        fn(*const OfflineRecognizer, cstr) -> *const OfflineStream;
    destroy_offline_stream = "SherpaOnnxDestroyOfflineStream": fn(*const OfflineStream);
    offline_stream_set_option = "SherpaOnnxOfflineStreamSetOption": fn(*const OfflineStream, cstr, cstr);
    accept_waveform_offline = "SherpaOnnxAcceptWaveformOffline": fn(*const OfflineStream, i32, *const c_float, i32);
    decode_offline_stream = "SherpaOnnxDecodeOfflineStream": fn(*const OfflineRecognizer, *const OfflineStream);
    get_offline_stream_result = "SherpaOnnxGetOfflineStreamResult":
        fn(*const OfflineStream) -> *const OfflineRecognizerResult;
    destroy_offline_recognizer_result = "SherpaOnnxDestroyOfflineRecognizerResult": fn(*const OfflineRecognizerResult);

    create_vad = "SherpaOnnxCreateVoiceActivityDetector":
        fn(*const VadModelConfig, c_float) -> *const VoiceActivityDetector;
    destroy_vad = "SherpaOnnxDestroyVoiceActivityDetector": fn(*const VoiceActivityDetector);
    vad_accept_waveform = "SherpaOnnxVoiceActivityDetectorAcceptWaveform":
        fn(*const VoiceActivityDetector, *const c_float, i32);
    vad_empty = "SherpaOnnxVoiceActivityDetectorEmpty": fn(*const VoiceActivityDetector) -> i32;
    vad_detected = "SherpaOnnxVoiceActivityDetectorDetected": fn(*const VoiceActivityDetector) -> i32;
    vad_pop = "SherpaOnnxVoiceActivityDetectorPop": fn(*const VoiceActivityDetector);
    vad_front = "SherpaOnnxVoiceActivityDetectorFront": fn(*const VoiceActivityDetector) -> *const SpeechSegment;
    destroy_speech_segment = "SherpaOnnxDestroySpeechSegment": fn(*const SpeechSegment);
    vad_flush = "SherpaOnnxVoiceActivityDetectorFlush": fn(*const VoiceActivityDetector);

    create_speaker_extractor = "SherpaOnnxCreateSpeakerEmbeddingExtractor":
        fn(*const SpeakerEmbeddingExtractorConfig) -> *const SpeakerEmbeddingExtractor;
    destroy_speaker_extractor = "SherpaOnnxDestroySpeakerEmbeddingExtractor": fn(*const SpeakerEmbeddingExtractor);
    speaker_extractor_dim = "SherpaOnnxSpeakerEmbeddingExtractorDim": fn(*const SpeakerEmbeddingExtractor) -> i32;
    speaker_extractor_create_stream = "SherpaOnnxSpeakerEmbeddingExtractorCreateStream":
        fn(*const SpeakerEmbeddingExtractor) -> *const OnlineStream;
    speaker_extractor_is_ready = "SherpaOnnxSpeakerEmbeddingExtractorIsReady":
        fn(*const SpeakerEmbeddingExtractor, *const OnlineStream) -> i32;
    speaker_extractor_compute = "SherpaOnnxSpeakerEmbeddingExtractorComputeEmbedding":
        fn(*const SpeakerEmbeddingExtractor, *const OnlineStream) -> *const c_float;
    speaker_extractor_destroy_embedding = "SherpaOnnxSpeakerEmbeddingExtractorDestroyEmbedding": fn(*const c_float);
    create_online_recognizer = "SherpaOnnxCreateOnlineRecognizer":
        fn(*const OnlineRecognizerConfig) -> *const OnlineRecognizer;
    destroy_online_recognizer = "SherpaOnnxDestroyOnlineRecognizer": fn(*const OnlineRecognizer);
    create_online_stream = "SherpaOnnxCreateOnlineStream": fn(*const OnlineRecognizer) -> *const OnlineStream;
    create_online_stream_with_hotwords = "SherpaOnnxCreateOnlineStreamWithHotwords":
        fn(*const OnlineRecognizer, cstr) -> *const OnlineStream;
    is_online_stream_ready = "SherpaOnnxIsOnlineStreamReady": fn(*const OnlineRecognizer, *const OnlineStream) -> i32;
    decode_online_stream = "SherpaOnnxDecodeOnlineStream": fn(*const OnlineRecognizer, *const OnlineStream);
    get_online_stream_result = "SherpaOnnxGetOnlineStreamResult":
        fn(*const OnlineRecognizer, *const OnlineStream) -> *const OnlineRecognizerResult;
    destroy_online_recognizer_result = "SherpaOnnxDestroyOnlineRecognizerResult": fn(*const OnlineRecognizerResult);
    online_stream_set_option = "SherpaOnnxOnlineStreamSetOption": fn(*const OnlineStream, cstr, cstr);
    online_stream_accept_waveform = "SherpaOnnxOnlineStreamAcceptWaveform":
        fn(*const OnlineStream, i32, *const c_float, i32);
    online_stream_input_finished = "SherpaOnnxOnlineStreamInputFinished": fn(*const OnlineStream);
    destroy_online_stream = "SherpaOnnxDestroyOnlineStream": fn(*const OnlineStream);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// Sizes and offsets printed by a C program compiled against the v2.0.4 `c-api.h`
    /// (x86_64, LP64/LLP64 give the same result: only pointers, int32 and float are used).
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn layout_matches_c_header() {
        assert_eq!(size_of::<OfflineModelConfig>(), 520);
        assert_eq!(size_of::<OfflineRecognizerConfig>(), 640);
        assert_eq!(offset_of!(OfflineRecognizerConfig, model_config), 8);
        assert_eq!(offset_of!(OfflineModelConfig, tokens), 96);
        assert_eq!(offset_of!(OfflineModelConfig, model_type), 120);
        assert_eq!(offset_of!(OfflineModelConfig, kaldi), 512);
        assert_eq!(offset_of!(OfflineRecognizerConfig, decoding_method), 544);
        assert_eq!(
            offset_of!(OfflineRecognizerConfig, ctc_fst_decoder_config),
            624
        );
        type W = OfflineWhisperModelConfig;
        assert_eq!(size_of::<W>(), 48);
        assert_eq!(
            [
                offset_of!(W, encoder),
                offset_of!(W, decoder),
                offset_of!(W, language),
                offset_of!(W, task),
                offset_of!(W, tail_paddings),
                offset_of!(W, enable_token_timestamps),
                offset_of!(W, enable_segment_timestamps),
            ],
            [0, 8, 16, 24, 32, 36, 40]
        );
        type S = OfflineSenseVoiceModelConfig;
        assert_eq!(size_of::<S>(), 24);
        assert_eq!([offset_of!(S, model), offset_of!(S, language), offset_of!(S, use_itn)], [0, 8, 16]);
        assert_eq!(offset_of!(OfflineModelConfig, whisper), 40);
        assert_eq!(offset_of!(OfflineModelConfig, telespeech_ctc), 144);
        assert_eq!(offset_of!(OfflineModelConfig, sense_voice), 152);
        assert_eq!(offset_of!(OfflineModelConfig, moonshine), 176);
        assert_eq!(size_of::<OfflineRecognizerResult>(), 128);
        assert_eq!(size_of::<OnlineModelConfig>(), 144);
        assert_eq!(offset_of!(OnlineModelConfig, tokens), 48);
        assert_eq!(offset_of!(OnlineModelConfig, model_type), 80);
        assert_eq!(offset_of!(OnlineModelConfig, kaldi), 136);
        assert_eq!(size_of::<OnlineRecognizerConfig>(), 280);
        assert_eq!(offset_of!(OnlineRecognizerConfig, decoding_method), 152);
        assert_eq!(offset_of!(OnlineRecognizerConfig, hotwords_file), 184);
        assert_eq!(offset_of!(OnlineRecognizerConfig, hotwords_score), 192);
        assert_eq!(offset_of!(OnlineRecognizerConfig, ctc_fst_decoder_config), 200);
        assert_eq!(offset_of!(OnlineRecognizerConfig, blank_penalty), 232);
        assert_eq!(offset_of!(OnlineRecognizerConfig, hr), 256);
        assert_eq!(size_of::<OnlineRecognizerResult>(), 48);
        assert_eq!(offset_of!(OnlineRecognizerResult, json), 40);
        assert_eq!(size_of::<VadModelConfig>(), 88);
        assert_eq!(offset_of!(VadModelConfig, ten_vad), 56);
        assert_eq!(size_of::<SpeechSegment>(), 24);
        assert_eq!(size_of::<SpeakerEmbeddingExtractorConfig>(), 24);
    }
}
