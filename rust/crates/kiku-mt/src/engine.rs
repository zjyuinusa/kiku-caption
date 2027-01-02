//! Encoder + merged decoder greedy decoding with a KV cache.

use crate::error::MtError;
use crate::tokenizer::{M2mTokenizer, EOS_ID};
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionInputValue, SessionInputs};
use ort::value::{DynValue, Tensor, TensorRef};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Intra-op threads for both sessions.
pub const INTRA_THREADS: usize = 2;
const LAYERS: usize = 12;
const HEADS: usize = 16;
const HEAD_DIM: usize = 64;
const HIDDEN: usize = 1024;

pub struct TranslateStats {
    pub text: String,
    pub millis: u128,
}

struct Past {
    decoder_key: DynValue,
    decoder_value: DynValue,
    encoder_key: DynValue,
    encoder_value: DynValue,
}

struct LayerNames {
    past_decoder_key: String,
    past_decoder_value: String,
    past_encoder_key: String,
    past_encoder_value: String,
    present_decoder_key: String,
    present_decoder_value: String,
    present_encoder_key: String,
    present_encoder_value: String,
}

pub struct M2m100 {
    encoder: Mutex<Session>,
    decoder: Mutex<Session>,
    tokenizer: M2mTokenizer,
    dir: PathBuf,
}

impl M2m100 {
    /// [`kiku_ctc::init_onnxruntime`] must already have opened the process-wide runtime.
    pub fn load(dir: &Path) -> Result<Self, MtError> {
        let encoder_path = dir.join("encoder.int8.onnx");
        let decoder_path = dir.join("decoder.int8.onnx");
        let tokenizer_path = dir.join("tokenizer.json");
        for path in [&encoder_path, &decoder_path, &tokenizer_path] {
            if !path.is_file() {
                return Err(MtError::ModelMissing(path.clone()));
            }
        }
        let encoder = load_session(&encoder_path)?;
        let decoder = load_session(&decoder_path)?;
        let tokenizer = M2mTokenizer::load(&tokenizer_path)?;
        tracing::info!(dir = %dir.display(), "loaded local M2M100 translation model");
        Ok(Self { encoder: Mutex::new(encoder), decoder: Mutex::new(decoder), tokenizer, dir: dir.to_path_buf() })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn translate(&self, text: &str, src: &str, tgt: &str) -> Result<TranslateStats, MtError> {
        let started = Instant::now();
        if kiku_core::same_language(src, tgt) {
            return Ok(TranslateStats { text: text.to_string(), millis: started.elapsed().as_millis() });
        }
        let tokens = self.greedy_ids(text, src, tgt)?;
        let text = self.tokenizer.decode_target(&tokens[1..], tgt)?;
        Ok(TranslateStats { text: text.trim().to_string(), millis: started.elapsed().as_millis() })
    }

    /// Greedy token ids after the decoder start token, used to compare engine revisions.
    pub fn greedy_ids(&self, text: &str, src: &str, tgt: &str) -> Result<Vec<i64>, MtError> {
        if kiku_core::same_language(src, tgt) {
            return Ok(Vec::new());
        }
        let src_ids = self.tokenizer.encode_source(text, src)?;
        let tgt_id = self.tokenizer.lang_id(tgt)? as i64;
        let src_len = src_ids.len();
        let max_new = src_len.saturating_mul(2).saturating_add(16);
        let attn = vec![1i64; src_len];
        let hidden = self.encode(&src_ids, &attn)?;
        let mut past = empty_past()?;
        let mut tokens: Vec<i64> = vec![EOS_ID as i64];
        for step in 0..=max_new {
            let decoder_ids = if step == 0 { tokens.as_slice() } else { std::slice::from_ref(tokens.last().unwrap()) };
            let (next, next_past) = self.decode_step(decoder_ids, &attn, &hidden, past, step > 0, if step == 0 { Some(tgt_id) } else { None })?;
            past = next_past;
            tokens.push(next);
            if step > 0 && next == EOS_ID as i64 {
                break;
            }
        }
        Ok(tokens)
    }

    fn encode(&self, ids: &[i64], attn: &[i64]) -> Result<DynValue, MtError> {
        let fail = |e: ort::Error| MtError::Translate(e.to_string());
        let input_ids = TensorRef::from_array_view(([1usize, ids.len()], ids)).map_err(fail)?;
        let attention = TensorRef::from_array_view(([1usize, attn.len()], attn)).map_err(fail)?;
        let mut session = self.encoder.lock().unwrap_or_else(|e| e.into_inner());
        let mut outputs = session.run(ort::inputs!["input_ids" => input_ids, "attention_mask" => attention]).map_err(fail)?;
        let hidden = outputs.remove("last_hidden_state").ok_or_else(|| MtError::Translate("encoder output last_hidden_state is missing".into()))?;
        let (shape, _) = hidden.try_extract_tensor::<f32>().map_err(fail)?;
        if shape.len() != 3 || shape[0] != 1 || shape[2] as usize != HIDDEN {
            return Err(MtError::Translate(format!("unexpected encoder shape {shape:?}")));
        }
        Ok(hidden)
    }

    fn decode_step(
        &self,
        ids: &[i64],
        attn: &[i64],
        hidden: &DynValue,
        past: [Past; LAYERS],
        use_cache: bool,
        forced: Option<i64>,
    ) -> Result<(i64, [Past; LAYERS]), MtError> {
        let fail = |e: ort::Error| MtError::Translate(e.to_string());
        let attn_t = TensorRef::from_array_view(([1usize, attn.len()], attn)).map_err(fail)?;
        let ids_t = TensorRef::from_array_view(([1usize, ids.len()], ids)).map_err(fail)?;
        let cache_flag = [use_cache];
        let cache_t = TensorRef::from_array_view(([1usize], cache_flag.as_slice())).map_err(fail)?;
        let names = layer_names();
        let mut session = self.decoder.lock().unwrap_or_else(|e| e.into_inner());
        let mut inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> = Vec::with_capacity(4 + LAYERS * 4);
        inputs.push((Cow::Borrowed("encoder_attention_mask"), attn_t.into()));
        inputs.push((Cow::Borrowed("input_ids"), ids_t.into()));
        inputs.push((Cow::Borrowed("encoder_hidden_states"), hidden.into()));
        inputs.push((Cow::Borrowed("use_cache_branch"), cache_t.into()));
        for (i, layer) in past.iter().enumerate() {
            inputs.push((Cow::Borrowed(names[i].past_decoder_key.as_str()), (&layer.decoder_key).into()));
            inputs.push((Cow::Borrowed(names[i].past_decoder_value.as_str()), (&layer.decoder_value).into()));
            inputs.push((Cow::Borrowed(names[i].past_encoder_key.as_str()), (&layer.encoder_key).into()));
            inputs.push((Cow::Borrowed(names[i].past_encoder_value.as_str()), (&layer.encoder_value).into()));
        }
        let mut outputs = session.run(SessionInputs::from(inputs)).map_err(fail)?;
        let next = if let Some(id) = forced {
            id
        } else {
            let (shape, logits) = outputs["logits"].try_extract_tensor::<f32>().map_err(fail)?;
            if shape.len() != 3 {
                return Err(MtError::Translate(format!("unexpected logits shape {shape:?}")));
            }
            let vocab = shape[2] as usize;
            argmax(&logits[logits.len() - vocab..])
        };
        let mut next_past = Vec::with_capacity(LAYERS);
        for (i, layer) in past.into_iter().enumerate() {
            next_past.push(Past {
                decoder_key: take_present(&mut outputs, &names[i].present_decoder_key)?,
                decoder_value: take_present(&mut outputs, &names[i].present_decoder_value)?,
                encoder_key: if use_cache { layer.encoder_key } else { take_present(&mut outputs, &names[i].present_encoder_key)? },
                encoder_value: if use_cache { layer.encoder_value } else { take_present(&mut outputs, &names[i].present_encoder_value)? },
            });
        }
        let next_past = next_past.try_into().map_err(|_| MtError::Translate("decoder past layout".into()))?;
        Ok((next, next_past))
    }
}

fn layer_names() -> &'static [LayerNames; LAYERS] {
    static NAMES: OnceLock<[LayerNames; LAYERS]> = OnceLock::new();
    NAMES.get_or_init(|| {
        std::array::from_fn(|i| LayerNames {
            past_decoder_key: format!("past_key_values.{i}.decoder.key"),
            past_decoder_value: format!("past_key_values.{i}.decoder.value"),
            past_encoder_key: format!("past_key_values.{i}.encoder.key"),
            past_encoder_value: format!("past_key_values.{i}.encoder.value"),
            present_decoder_key: format!("present.{i}.decoder.key"),
            present_decoder_value: format!("present.{i}.decoder.value"),
            present_encoder_key: format!("present.{i}.encoder.key"),
            present_encoder_value: format!("present.{i}.encoder.value"),
        })
    })
}

fn take_present(outputs: &mut ort::session::SessionOutputs<'_>, name: &str) -> Result<DynValue, MtError> {
    outputs.remove(name).ok_or_else(|| MtError::Translate(format!("decoder output {name} is missing")))
}

fn empty_kv() -> Result<DynValue, MtError> {
    let tensor = Tensor::<f32>::from_array(([1usize, HEADS, 0, HEAD_DIM], Vec::<f32>::new())).map_err(|e| MtError::Translate(e.to_string()))?;
    Ok(tensor.into_dyn())
}

fn empty_past() -> Result<[Past; LAYERS], MtError> {
    let mut layers = Vec::with_capacity(LAYERS);
    for _ in 0..LAYERS {
        layers.push(Past { decoder_key: empty_kv()?, decoder_value: empty_kv()?, encoder_key: empty_kv()?, encoder_value: empty_kv()? });
    }
    layers.try_into().map_err(|_| MtError::Translate("decoder past layout".into()))
}

fn argmax(logits: &[f32]) -> i64 {
    logits.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal)).map(|(i, _)| i as i64).unwrap_or(EOS_ID as i64)
}

fn load_session(path: &Path) -> Result<Session, MtError> {
    // The environment lives in kiku-ctc; Session::builder needs it. Re-use the same builder
    // path as the CTC model: init_onnxruntime must have succeeded, which creates the env.
    let env = kiku_ctc::ort_environment().map_err(|e| MtError::Runtime(e.to_string()))?;
    Session::builder(env)
        .and_then(|b| b.with_optimization_level(GraphOptimizationLevel::Level3).map_err(Into::into))
        .and_then(|b| b.with_intra_threads(INTRA_THREADS).map_err(Into::into))
        .and_then(|b| b.with_inter_threads(1).map_err(Into::into))
        .and_then(|b| b.with_memory_pattern(false).map_err(Into::into))
        .and_then(|b| b.with_intra_op_spinning(false).map_err(Into::into))
        .and_then(|b| b.with_inter_op_spinning(false).map_err(Into::into))
        .map_err(|e: ort::Error| MtError::Load(e.to_string()))?
        .commit_from_file(path)
        .map_err(|e| MtError::Load(e.to_string()))
}
