//! Round-trip: Supertonic WAVs from `kiku-sherpa` real tests, recognized by TinyASR.
//! Skipped unless `KIKU_SHERPA_REAL=1`.

use kiku_core::LocalModelType;
use kiku_speech::OfflineTranscriber;
use kiku_tinyasr::{TinyasrPaths, TinyasrRecognizer, TinyasrSpec};
use std::path::{Path, PathBuf};

fn enabled() -> bool {
    std::env::var("KIKU_SHERPA_REAL").is_ok_and(|v| v == "1")
}

fn wav_f32_16k(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    let mut pos = 12;
    let mut rate = 16_000u32;
    let data = loop {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if id == b"fmt " {
            rate = u32::from_le_bytes(bytes[pos + 12..pos + 16].try_into().unwrap());
        }
        if id == b"data" {
            break &bytes[pos + 8..(pos + 8 + len).min(bytes.len())];
        }
        pos += 8 + len + (len & 1);
    };
    let pcm: Vec<f32> = data.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
    if rate == 16_000 {
        return pcm;
    }
    let out_len = (pcm.len() as u64 * 16_000 / rate as u64) as usize;
    (0..out_len)
        .map(|i| {
            let src = i as f32 * (rate as f32 / 16_000.0);
            let a = src.floor() as usize;
            let b = (a + 1).min(pcm.len().saturating_sub(1));
            let t = src - a as f32;
            pcm[a] * (1.0 - t) + pcm[b] * t
        })
        .collect()
}

fn required_dir(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_else(|| panic!("{name} must be set for the real round-trip test"))
}

fn load(lang: &str, tzf: &str) -> TinyasrRecognizer {
    let dir = required_dir("KIKU_TINYASR_DIR");
    TinyasrRecognizer::load(&TinyasrSpec {
        model_type: LocalModelType::TinyAsrOffline,
        paths: TinyasrPaths { tzf: dir.join(tzf), vad: dir.join("silero_vad.onnx") },
        num_threads: 2,
        language: lang.into(),
        hotwords: None,
        hotword_score: None,
    })
    .unwrap()
}

fn heard(text: &str, needles: &[&str]) -> bool {
    let lower = text.to_lowercase();
    needles.iter().any(|n| lower.contains(&n.to_lowercase()) || text.contains(n))
}

#[test]
fn preview_takes_at_most_its_documented_length() {
    if !enabled() {
        eprintln!("skipped: set KIKU_SHERPA_REAL=1");
        return;
    }
    let dir = required_dir("KIKU_TINYASR_DIR");
    let models = tinyasr::Models::load_file(dir.join("ja.tzf"), dir.join("silero_vad.onnx")).unwrap();
    let limit = (tinyasr::PREVIEW_SECONDS * tinyasr::SAMPLE_RATE) as usize;
    for (n, fits) in [(limit, true), (limit + 1, false)] {
        let mut t = tinyasr::Transcription::new(&models, "ja", 1).unwrap();
        t.push(&vec![0.0; n]);
        assert_eq!(t.preview().is_some(), fits, "{n} samples");
    }
}

#[test]
fn synthesized_ja_and_en_are_recognized() {
    if !enabled() {
        eprintln!("skipped: set KIKU_SHERPA_REAL=1");
        return;
    }
    let out = required_dir("KIKU_TTS_OUT");
    let en = load("en", "en-ru-uk.tzf");
    let ja = load("ja", "ja.tzf");
    let en_wav = wav_f32_16k(&out.join("en-0.wav"));
    let ja_wav = wav_f32_16k(&out.join("ja-3.wav"));
    let en_text = en.transcribe(&en_wav).unwrap();
    let ja_text = ja.transcribe(&ja_wav).unwrap();
    eprintln!("en ASR: {en_text}");
    eprintln!("ja ASR: {ja_text}");
    assert!(heard(&en_text, &["push", "talk", "interpretation", "test", "this"]), "en ASR missed the sentence: {en_text}");
    assert!(heard(&ja_text, &["通訳", "試聴", "押して", "話す", "これ"]), "ja ASR missed the sentence: {ja_text}");
    for (model, wav, text) in [(&en, &en_wav, &en_text), (&ja, &ja_wav, &ja_text)] {
        let live = model.transcribe_partial(wav).unwrap();
        eprintln!("live: {live}");
        // The same sentence, apart from a few words the cheaper search hears differently.
        let chars = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<Vec<_>>();
        let (live_chars, final_chars) = (chars(&live), chars(text));
        assert!(live_chars.len() * 10 >= final_chars.len() * 7, "live text lost part of the sentence: {live} / {text}");
        assert!(!live.ends_with(['.', '。']), "live text closed the sentence: {live}");
        // Nothing to hear, too short, not a whole number of frames, longer than one pass takes.
        assert_eq!(model.transcribe_partial(&[]).unwrap(), "");
        assert_eq!(model.transcribe_partial(&[0.0; 100]).unwrap(), "");
        assert_eq!(model.transcribe_partial(&vec![0.0; 32_000]).unwrap(), "");
        for n in [3_200, 3_201, 16_039] {
            model.transcribe_partial(&wav[..n]).unwrap();
        }
        for n in [20 * 16_000, 20 * 16_000 + 1, 25 * 16_000] {
            let long: Vec<f32> = wav.iter().copied().cycle().take(n).collect();
            assert!(!model.transcribe_partial(&long).unwrap().is_empty());
        }
    }
}
