//! M2M100 tokenizer from Hugging Face `tokenizer.json`.
//!
//! Xenova's export prefixes `__en__` in the post-processor, so encoding always skips special
//! tokens and the caller prepends the source-language id and appends EOS. The published
//! `tokenizer.json` also lists BPE merges whose pieces are missing from the vocab; those merges
//! are dropped before the `tokenizers` crate loads the file.

use crate::error::MtError;
use serde_json::Value;
use std::path::Path;
use tokenizers::Tokenizer;

pub const EOS_ID: u32 = 2;
pub const PAD_ID: u32 = 1;
pub const BOS_ID: u32 = 0;

pub struct M2mTokenizer {
    inner: Tokenizer,
}

impl M2mTokenizer {
    pub fn load(path: &Path) -> Result<Self, MtError> {
        if !path.is_file() {
            return Err(MtError::ModelMissing(path.to_path_buf()));
        }
        let raw = std::fs::read_to_string(path).map_err(|e| MtError::Load(e.to_string()))?;
        Self::from_json(&raw)
    }

    pub fn from_json(raw: &str) -> Result<Self, MtError> {
        let json = repair_tokenizer_json(raw)?;
        let inner = Tokenizer::from_bytes(json.as_bytes()).map_err(|e| MtError::Load(format!("tokenizer.json: {e}")))?;
        Ok(Self { inner })
    }

    pub fn lang_id(&self, lang: &str) -> Result<u32, MtError> {
        let tag = language_token(lang)?;
        self.inner.token_to_id(&tag).ok_or_else(|| MtError::Language(lang.to_string()))
    }

    /// Source ids: `[src_lang] tokens [eos]`.
    pub fn encode_source(&self, text: &str, src_lang: &str) -> Result<Vec<i64>, MtError> {
        let lang = self.lang_id(src_lang)?;
        let encoding = self.inner.encode(text, false).map_err(|e| MtError::Translate(e.to_string()))?;
        let mut ids = Vec::with_capacity(encoding.len() + 2);
        ids.push(lang as i64);
        ids.extend(encoding.get_ids().iter().map(|&id| id as i64));
        ids.push(EOS_ID as i64);
        Ok(ids)
    }

    pub fn decode_target(&self, ids: &[i64], tgt_lang: &str) -> Result<String, MtError> {
        let tgt = self.lang_id(tgt_lang)?;
        let kept: Vec<u32> = ids
            .iter()
            .copied()
            .filter(|&id| id != EOS_ID as i64 && id != tgt as i64 && id != BOS_ID as i64 && id != PAD_ID as i64)
            .map(|id| id as u32)
            .collect();
        self.inner.decode(&kept, true).map_err(|e| MtError::Translate(e.to_string()))
    }
}

/// M2M100 knows every caption language under the same code, except Cantonese.
pub fn language_token(lang: &str) -> Result<String, MtError> {
    let code = match kiku_core::local_language(lang) {
        // M2M100 has no Cantonese; treat it as Chinese so a yue caption can still be rewritten.
        Some("yue") => "zh",
        Some(code) => code,
        None => return Err(MtError::Language(lang.to_string())),
    };
    Ok(format!("__{code}__"))
}

/// Drop BPE merges whose pieces (or joined form) are missing from the vocab. The Xenova file
/// fails to load otherwise (`Token 'ଙ' out of vocabulary`).
pub fn repair_tokenizer_json(raw: &str) -> Result<String, MtError> {
    let mut value: Value = serde_json::from_str(raw).map_err(|e| MtError::Load(e.to_string()))?;
    let Some(model) = value.get_mut("model") else { return Ok(raw.to_string()) };
    let Some(vocab) = model.get("vocab").and_then(Value::as_object) else { return Ok(raw.to_string()) };
    let Some(merges) = model.get("merges").and_then(Value::as_array) else { return Ok(raw.to_string()) };
    let mut kept = Vec::with_capacity(merges.len());
    let mut dropped = 0usize;
    for merge in merges {
        let Some(text) = merge.as_str() else {
            kept.push(merge.clone());
            continue;
        };
        let Some((a, b)) = text.split_once(' ') else {
            kept.push(merge.clone());
            continue;
        };
        let joined = format!("{a}{b}");
        if vocab.contains_key(a) && vocab.contains_key(b) && vocab.contains_key(&joined) {
            kept.push(merge.clone());
        } else {
            dropped += 1;
        }
    }
    if dropped > 0 {
        tracing::info!(dropped, "dropped tokenizer merges whose pieces are missing from the vocab");
        model["merges"] = Value::Array(kept);
        serde_json::to_string(&value).map_err(|e| MtError::Load(e.to_string()))
    } else {
        Ok(raw.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_tokens_cover_the_caption_languages() {
        assert_eq!(language_token("ja-JP").unwrap(), "__ja__");
        assert_eq!(language_token("zh").unwrap(), "__zh__");
        assert_eq!(language_token("en").unwrap(), "__en__");
        assert_eq!(language_token("yue").unwrap(), "__zh__");
        for code in kiku_core::LOCAL_LANGUAGES.into_iter().filter(|c| *c != "yue") {
            assert_eq!(language_token(code).unwrap(), format!("__{code}__"));
        }
        assert!(language_token("sw").is_err());
        assert!(language_token("auto").is_err());
    }

    #[test]
    fn repair_drops_merges_missing_from_the_vocab() {
        let raw = r#"{
            "model": {
                "vocab": {"a": 0, "b": 1, "ab": 2},
                "merges": ["a b", "x y"]
            }
        }"#;
        let repaired = repair_tokenizer_json(raw).unwrap();
        let v: Value = serde_json::from_str(&repaired).unwrap();
        assert_eq!(v["model"]["merges"], serde_json::json!(["a b"]));
    }
}
