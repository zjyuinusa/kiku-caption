//! Caption translation for the extension, through the host's own [`Translator`] (the provider,
//! key and glossary stay inside the app; the extension only sends text and gets text back).
//!
//! A batch of neighbouring cues is sent as one request of numbered lines, `[1] …`, so the model
//! sees the context; preceding lines ride along with their own numbers and their translations are
//! discarded. Lines the answer does not account for are translated one by one (bounded), and a
//! request is cut into chunks that stay well under the translator's input limit.

use crate::protocol::{CueIn, CueOut};
use kiku_ai::{prompt_version_for, ApiError, Glossary, TranslationRequest, Translator};
use std::sync::Arc;

/// Characters per request (the translator refuses more than 4000 UTF-16 units).
const MAX_BATCH_CHARS: usize = 1_500;
/// Single-line retries for lines a batch answer lost.
const MAX_FALLBACKS: usize = 8;

/// What the host lends the bridge for translation.
#[derive(Clone)]
pub struct TranslatorHandle {
    pub translator: Arc<dyn Translator>,
    /// The model of the translation feature.
    pub model: String,
    /// The glossary for a source language (the active dictionary of the app; empty in the CLI).
    pub glossary: Arc<dyn Fn(&str) -> Glossary + Send + Sync>,
}

impl TranslatorHandle {
    fn request(&self, text: String, source: &str, target: &str) -> TranslationRequest {
        TranslationRequest {
            text,
            source_language: source.to_string(),
            target_language: target.to_string(),
            model: self.model.clone(),
            prompt_version: prompt_version_for(source, target),
            glossary: (self.glossary)(source),
        }
    }

    /// One line (a final caption of an audio session).
    pub async fn translate_line(&self, text: &str, source: &str, target: &str) -> Result<String, ApiError> {
        self.translator.translate(&self.request(text.to_string(), source, target)).await
    }

    /// Cues in order, with optional preceding context lines.
    pub async fn translate_cues(&self, cues: &[CueIn], context: &[String], source: &str, target: &str) -> Vec<CueOut> {
        let source = kiku_core::language_tag(source);
        let target = kiku_core::language_tag(target);
        if kiku_core::same_language(&source, &target) {
            return cues.iter().map(|c| CueOut { id: c.id, text: Some(c.text.clone()), error: None }).collect();
        }
        let mut out = Vec::with_capacity(cues.len());
        let mut context: Vec<String> = context.iter().filter(|c| !c.trim().is_empty()).cloned().collect();
        for chunk in chunks(cues, MAX_BATCH_CHARS) {
            let texts: Vec<String> = chunk.iter().map(|c| one_line(&c.text)).collect();
            let mut results: Vec<Option<String>> = vec![None; chunk.len()];
            let mut error: Option<String> = None;
            let nonempty: Vec<usize> = (0..texts.len()).filter(|&i| !texts[i].is_empty()).collect();
            for &i in (0..texts.len()).collect::<Vec<_>>().iter().filter(|i| texts[**i].is_empty()) {
                results[i] = Some(String::new());
            }
            if nonempty.len() == 1 && context.is_empty() {
                let i = nonempty[0];
                match self.translate_line(&texts[i], &source, &target).await {
                    Ok(t) => results[i] = Some(one_line(&t)),
                    Err(e) => error = Some(e.code.as_str().to_string()),
                }
            } else if !nonempty.is_empty() {
                let lines: Vec<&str> = nonempty.iter().map(|&i| texts[i].as_str()).collect();
                let ctx: Vec<&str> = context.iter().map(String::as_str).collect();
                let request = compose_batch(&ctx, &lines);
                match self.translator.translate(&self.request(request, &source, &target)).await {
                    Ok(answer) => {
                        let parsed = parse_batch(&answer, ctx.len(), lines.len());
                        for (k, &i) in nonempty.iter().enumerate() {
                            results[i] = parsed[k].clone();
                        }
                    }
                    Err(e) => error = Some(e.code.as_str().to_string()),
                }
                if error.is_none() {
                    let missing: Vec<usize> = nonempty.iter().copied().filter(|&i| results[i].is_none()).collect();
                    if !missing.is_empty() {
                        tracing::info!(missing = missing.len(), lines = nonempty.len(), "bridge batch answer incomplete; retrying lines");
                    }
                    for (n, i) in missing.into_iter().enumerate() {
                        if n >= MAX_FALLBACKS {
                            break;
                        }
                        match self.translate_line(&texts[i], &source, &target).await {
                            Ok(t) => results[i] = Some(one_line(&t)),
                            Err(e) => {
                                error = Some(e.code.as_str().to_string());
                                break;
                            }
                        }
                    }
                }
            }
            for (cue, result) in chunk.iter().zip(results) {
                out.push(match result {
                    Some(text) => CueOut { id: cue.id, text: Some(text), error: None },
                    None => CueOut { id: cue.id, text: None, error: Some(error.clone().unwrap_or_else(|| "InvalidResponse".into())) },
                });
            }
            // The next chunk sees the end of this one as context.
            context = chunk.iter().rev().take(3).rev().map(|c| one_line(&c.text)).collect();
        }
        out
    }
}

/// Splits cues into runs of at most `max_chars` characters (a single longer cue is its own run).
fn chunks(cues: &[CueIn], max_chars: usize) -> Vec<&[CueIn]> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut size = 0;
    for (i, cue) in cues.iter().enumerate() {
        let n = cue.text.chars().count() + 6;
        if i > start && size + n > max_chars {
            out.push(&cues[start..i]);
            start = i;
            size = 0;
        }
        size += n;
    }
    if start < cues.len() {
        out.push(&cues[start..]);
    }
    out
}

/// Caption text on one line (a line break would break the numbered format).
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `[1] context…` then `[k+1] line…`, one per line.
pub fn compose_batch(context: &[&str], lines: &[&str]) -> String {
    context.iter().chain(lines.iter()).enumerate().map(|(i, t)| format!("[{}] {}", i + 1, t)).collect::<Vec<_>>().join("\n")
}

/// The translations of the `lines` part of a numbered answer (context numbers are skipped). Lines
/// without a marker continue the previous entry. `None` where the answer has no such number.
pub fn parse_batch(answer: &str, context: usize, lines: usize) -> Vec<Option<String>> {
    let mut entries: Vec<(usize, String)> = Vec::new();
    for raw in answer.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((n, rest)) = marker(line) {
            entries.push((n, rest.trim().to_string()));
        } else if let Some(last) = entries.last_mut() {
            last.1.push(' ');
            last.1.push_str(line);
        }
    }
    let mut out = vec![None; lines];
    for (n, text) in entries {
        if n > context && n <= context + lines && out[n - context - 1].is_none() && !text.is_empty() {
            out[n - context - 1] = Some(text);
        }
    }
    out
}

/// `[12] text`, `［12］text`, `12. text` → (12, text).
fn marker(line: &str) -> Option<(usize, &str)> {
    let (open, close) = if line.starts_with('[') {
        ("[", "]")
    } else if line.starts_with('［') {
        ("［", "］")
    } else {
        let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() || digits.len() > 4 {
            return None;
        }
        let rest = &line[digits.len()..];
        let rest = rest.strip_prefix('.').or_else(|| rest.strip_prefix('、')).or_else(|| rest.strip_prefix(')'))?;
        return Some((digits.parse().ok()?, rest));
    };
    let inner = &line[open.len()..];
    let end = inner.find(close)?;
    let n = inner[..end].trim().parse().ok()?;
    Some((n, &inner[end + close.len()..]))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use async_trait::async_trait;
    use kiku_core::TranslationErrorCode;
    use std::sync::Mutex;

    /// Echoes numbered lines as `<target>:<text>` (keeping the markers), or plain lines.
    pub(crate) struct EchoTranslator {
        pub requests: Mutex<Vec<String>>,
        /// Drop this marker number from batch answers (to exercise the fallback).
        pub drop: Option<usize>,
        pub fail: bool,
    }

    impl EchoTranslator {
        pub(crate) fn new() -> Self {
            Self { requests: Mutex::new(Vec::new()), drop: None, fail: false }
        }
    }

    #[async_trait]
    impl Translator for EchoTranslator {
        async fn translate(&self, req: &TranslationRequest) -> Result<String, ApiError> {
            self.requests.lock().unwrap().push(req.text.clone());
            if self.fail {
                return Err(ApiError::new(TranslationErrorCode::RateLimited, "slow down"));
            }
            let lines: Vec<String> = req
                .text
                .lines()
                .filter_map(|l| match marker(l) {
                    Some((n, _)) if Some(n) == self.drop => None,
                    Some((n, t)) => Some(format!("[{n}] {}:{}", req.target_language, t.trim())),
                    None => Some(format!("{}:{}", req.target_language, l)),
                })
                .collect();
            Ok(lines.join("\n"))
        }
    }

    pub(crate) fn handle(t: Arc<EchoTranslator>) -> TranslatorHandle {
        TranslatorHandle { translator: t, model: "m".into(), glossary: Arc::new(|_| Glossary::default()) }
    }

    fn cues(texts: &[&str]) -> Vec<CueIn> {
        texts.iter().enumerate().map(|(i, t)| CueIn { id: i as u64 + 10, text: t.to_string() }).collect()
    }

    #[test]
    fn composes_and_parses_numbered_batches() {
        assert_eq!(compose_batch(&["ctx"], &["a", "b"]), "[1] ctx\n[2] a\n[3] b");
        assert_eq!(parse_batch("[1] C\n[2] A\n[3] B", 1, 2), vec![Some("A".into()), Some("B".into())]);
        assert_eq!(parse_batch("［2］A\ncontinued\n3. B", 1, 2), vec![Some("A continued".into()), Some("B".into())]);
        assert_eq!(parse_batch("[2] A", 1, 2), vec![Some("A".into()), None]);
        assert_eq!(parse_batch("free text without markers", 0, 1), vec![None]);
        assert_eq!(parse_batch("[9] out of range\n[1] x", 0, 1), vec![Some("x".into())]);
    }

    #[test]
    fn chunks_respect_the_size_budget() {
        let long = "x".repeat(900);
        let c = cues(&[&long, &long, "short"]);
        let parts = chunks(&c, 1_500);
        assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[tokio::test]
    async fn batches_keep_context_out_of_the_answer() {
        let t = Arc::new(EchoTranslator::new());
        let out = handle(t.clone()).translate_cues(&cues(&["Hello", "world\nagain"]), &["Before".into()], "en", "zh-Hans").await;
        assert_eq!(out.iter().map(|c| (c.id, c.text.clone())).collect::<Vec<_>>(), vec![(10, Some("zh:Hello".into())), (11, Some("zh:world again".into()))]);
        assert_eq!(t.requests.lock().unwrap().as_slice(), ["[1] Before\n[2] Hello\n[3] world again"]);
    }

    #[tokio::test]
    async fn lost_lines_fall_back_to_single_requests_and_errors_are_reported() {
        let mut echo = EchoTranslator::new();
        echo.drop = Some(2);
        let t = Arc::new(echo);
        let out = handle(t.clone()).translate_cues(&cues(&["a", "b"]), &[], "en", "ja").await;
        assert_eq!(out[0].text.as_deref(), Some("ja:a"));
        assert_eq!(out[1].text.as_deref(), Some("ja:b"));
        assert_eq!(t.requests.lock().unwrap().len(), 2, "one batch + one single-line retry");

        let mut failing = EchoTranslator::new();
        failing.fail = true;
        let out = handle(Arc::new(failing)).translate_cues(&cues(&["a"]), &[], "en", "ja").await;
        assert_eq!(out[0].error.as_deref(), Some("RateLimited"));
        assert!(out[0].text.is_none());
    }

    #[tokio::test]
    async fn same_language_and_empty_lines_need_no_request() {
        let t = Arc::new(EchoTranslator::new());
        let out = handle(t.clone()).translate_cues(&cues(&["hi"]), &[], "en-US", "en").await;
        assert_eq!(out[0].text.as_deref(), Some("hi"));
        let out = handle(t.clone()).translate_cues(&cues(&["  "]), &[], "en", "ja").await;
        assert_eq!(out[0].text.as_deref(), Some(""));
        assert!(t.requests.lock().unwrap().is_empty());
    }
}
