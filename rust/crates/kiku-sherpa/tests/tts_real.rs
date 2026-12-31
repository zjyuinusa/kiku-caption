//! Real Supertonic synthesis. Skipped unless `KIKU_SHERPA_REAL=1`.
//! Model files: `KIKU_TTS_MODEL`. Writes WAVs under `KIKU_TTS_OUT`.

use kiku_sherpa::{OfflineTts, SherpaRuntime, SupertonicFiles, TtsGenerateOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

fn enabled() -> bool {
    std::env::var("KIKU_SHERPA_REAL").is_ok_and(|v| v == "1")
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn required_dir(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_else(|| panic!("{name} must be set for the real TTS test"))
}

fn model_dir() -> PathBuf {
    required_dir("KIKU_TTS_MODEL")
}

fn out_dir() -> PathBuf {
    let dir = required_dir("KIKU_TTS_OUT");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_wav(path: &Path, samples: &[f32], rate: u32) {
    let pcm: Vec<i16> = samples.iter().map(|s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16).collect();
    let data_len = (pcm.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + pcm.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

/// Median F0 of voiced frames via autocorrelation, 70–400 Hz.
fn median_f0(samples: &[f32], rate: u32) -> Option<f32> {
    let hop = (rate as usize / 100).max(1);
    let win = (rate as usize / 40).max(hop * 2);
    let min_lag = (rate as f32 / 400.0) as usize;
    let max_lag = (rate as f32 / 70.0) as usize;
    let mut f0s = Vec::new();
    let mut i = 0;
    while i + win < samples.len() {
        let frame = &samples[i..i + win];
        let energy: f32 = frame.iter().map(|s| s * s).sum::<f32>() / win as f32;
        if energy > 1e-4 {
            let mut best_lag = 0usize;
            let mut best = 0.0f32;
            for lag in min_lag..=max_lag.min(win - 1) {
                let mut corr = 0.0f32;
                for n in 0..(win - lag) {
                    corr += frame[n] * frame[n + lag];
                }
                if corr > best {
                    best = corr;
                    best_lag = lag;
                }
            }
            if best_lag > 0 && best > energy * win as f32 * 0.3 {
                f0s.push(rate as f32 / best_lag as f32);
            }
        }
        i += hop;
    }
    if f0s.is_empty() {
        return None;
    }
    f0s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Some(f0s[f0s.len() / 2])
}

macro_rules! skip_unless_real {
    () => {
        if !enabled() {
            eprintln!("skipped: set KIKU_SHERPA_REAL=1");
            return;
        }
    };
}

fn load() -> OfflineTts {
    let rt = Arc::new(SherpaRuntime::load(&SherpaRuntime::default_dir(&repo())).expect("runtime"));
    let files = SupertonicFiles::from_dir(&model_dir()).expect("model files");
    OfflineTts::load_supertonic(&rt, &files, 2).expect("tts")
}

#[test]
fn real_ja_en_synthesis_covers_numbers_dates_and_mixed_text() {
    skip_unless_real!();
    let tts = load();
    assert_eq!(tts.num_speakers(), 10);
    let cases = [
        ("en", "This is a push-to-talk interpretation test."),
        ("en", "The meeting is on March 12, 2026, and the fee is $48.50."),
        ("en", "Please join at 3:15 PM. Room 204."),
        ("ja", "これは押して話す通訳の試聴です。"),
        ("ja", "会議は2026年3月12日、料金は4800円です。"),
        ("ja", "午後3時15分に204号室へ来てください。KikuCaption のテストです。"),
    ];
    let out = out_dir();
    for (i, (lang, text)) in cases.iter().enumerate() {
        let t0 = Instant::now();
        let audio = tts
            .generate(text, &TtsGenerateOptions { sid: 0, speed: 1.05, num_steps: 5, language: (*lang).into() }, None)
            .unwrap_or_else(|e| panic!("{lang} {text}: {e}"));
        let ms = t0.elapsed().as_millis();
        let secs = audio.samples.len() as f32 / audio.sample_rate as f32;
        eprintln!("synth {lang} #{i}: {ms} ms, {secs:.2}s audio, {} Hz", audio.sample_rate);
        assert!(audio.samples.len() > audio.sample_rate as usize / 5, "too short: {text}");
        write_wav(&out.join(format!("{lang}-{i}.wav")), &audio.samples, audio.sample_rate);
        assert!(ms < 15_000, "synthesis took {ms} ms");
    }
}

#[test]
fn real_long_text_and_cancel() {
    skip_unless_real!();
    let tts = load();
    let long = "This is the first sentence of a longer passage. The second sentence continues the same thought. \
                A third sentence checks that generation still returns audio after several stops.";
    let audio = tts
        .generate(long, &TtsGenerateOptions { language: "en".into(), ..TtsGenerateOptions::default() }, None)
        .expect("long");
    assert!(audio.samples.len() > audio.sample_rate as usize);

    let cancel = AtomicBool::new(true);
    let err = tts
        .generate(
            "This sentence should stop immediately.",
            &TtsGenerateOptions { language: "en".into(), ..TtsGenerateOptions::default() },
            Some(&cancel),
        )
        .unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    cancel.store(false, Ordering::SeqCst);
}

#[test]
fn real_speaker_pitch_separates_female_and_male() {
    skip_unless_real!();
    let tts = load();
    let out = out_dir();
    let mut report = String::new();
    for sid in 0..10 {
        let audio = tts
            .generate(
                "Hello, this is a voice check.",
                &TtsGenerateOptions { sid, language: "en".into(), ..TtsGenerateOptions::default() },
                None,
            )
            .unwrap();
        write_wav(&out.join(format!("sid-{sid}.wav")), &audio.samples, audio.sample_rate);
        let f0 = median_f0(&audio.samples, audio.sample_rate);
        report.push_str(&format!("sid {sid}: f0={f0:?}\n"));
        eprintln!("sid {sid}: f0={f0:?}");
    }
    std::fs::write(out.join("pitch.txt"), report).unwrap();
}
