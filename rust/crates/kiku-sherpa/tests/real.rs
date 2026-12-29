//! Tests against the real sherpa-onnx runtime and models. Skipped unless `KIKU_SHERPA_REAL=1`.
//! Needs `tools/sherpa-onnx` (scripts/fetch-sherpa-onnx.sh) and the dev assets in `asr-bench/`:
//! the Nemotron (ja, en) and X-ASR streaming models (`asr-bench/streaming/models/`), `common/silero_vad.onnx`,
//! `speaker/3dspeaker_..._common.onnx`, `data/136_5min.wav`, `data/en_5min.wav` and
//! `data/zh_meeting_5min.wav` (`asr-bench/multilang/README.md`). Run with `-- --nocapture` to see
//! timings.

use kiku_sherpa::{
    HotwordSpelling, LEAD_PADDING_SECONDS, OnlineModelConfig, OnlineRecognizer, SHERPA_ONNX_VERSION, SherpaRuntime,
    SileroVad, SpeakerEmbedder, SpeakerEmbedderConfig, VadConfig, cosine_similarity,
};
use kiku_speech::{OfflineTranscriber, SpeechSegment, VoiceActivityDetector};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const SR: usize = 16_000;

fn enabled() -> bool {
    std::env::var("KIKU_SHERPA_REAL").is_ok_and(|v| v == "1")
}

/// The KikuCaption checkout (`KIKU_SHERPA_REPO` overrides it, e.g. when building a copy of the crate).
fn repo() -> PathBuf {
    match std::env::var_os("KIKU_SHERPA_REPO") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap(),
    }
}

fn bench(rel: &str) -> PathBuf {
    repo().join("asr-bench").join(rel)
}

fn runtime() -> Arc<SherpaRuntime> {
    static RT: OnceLock<Arc<SherpaRuntime>> = OnceLock::new();
    RT.get_or_init(|| {
        let t = Instant::now();
        let rt =
            SherpaRuntime::load(&SherpaRuntime::default_dir(&repo())).expect("load sherpa-onnx");
        eprintln!(
            "runtime load: {:?} (sherpa-onnx {}, onnxruntime {})",
            t.elapsed(),
            rt.version(),
            rt.onnxruntime_version()
        );
        rt
    })
    .clone()
}

/// Reads a 16-bit mono PCM WAV as floats, optionally only `[from, to)` seconds.
fn wav(rel: &str, from: f64, to: f64) -> Vec<f32> {
    let bytes = std::fs::read(bench(rel)).unwrap();
    let mut pos = 12;
    let data = loop {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if id == b"data" {
            break &bytes[pos + 8..(pos + 8 + len).min(bytes.len())];
        }
        pos += 8 + len + (len & 1);
    };
    let pcm: Vec<i16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    let a = ((from * SR as f64) as usize).min(pcm.len());
    let b = ((to * SR as f64) as usize).min(pcm.len());
    kiku_speech::i16_to_f32(&pcm[a..b])
}

fn vad_config() -> VadConfig {
    VadConfig {
        model: bench("common/silero_vad.onnx"),
        threshold: 0.5,
        min_silence_ms: 500,
        min_speech_ms: 250,
        max_speech_seconds: 15.0,
        num_threads: 1,
    }
}

fn speaker_model() -> SpeakerEmbedderConfig {
    SpeakerEmbedderConfig {
        model: bench("speaker/3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx"),
        num_threads: 4,
    }
}

macro_rules! skip_unless_real {
    () => {
        if !enabled() {
            eprintln!("skipped: set KIKU_SHERPA_REAL=1");
            return;
        }
    };
}

#[test]
fn runtime_reports_pinned_version() {
    skip_unless_real!();
    assert_eq!(runtime().version(), SHERPA_ONNX_VERSION);
}

fn nemotron(hotwords: bool) -> OnlineModelConfig {
    let dir = bench("streaming/models/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11");
    let mut cfg = OnlineModelConfig::new(
        dir.join("encoder.int8.onnx"),
        dir.join("decoder.int8.onnx"),
        dir.join("joiner.int8.onnx"),
        dir.join("tokens.txt"),
        4,
    );
    cfg.language = Some("ja".into());
    cfg.hotwords = hotwords;
    cfg.hotword_spelling = HotwordSpelling::Characters;
    cfg
}

#[test]
fn nemotron_streams_japanese_and_decodes_hotwords() {
    skip_unless_real!();
    let rt = runtime();
    let t = Instant::now();
    let rec = OnlineRecognizer::new(&rt, &nemotron(false)).unwrap();
    eprintln!("Nemotron load: {:?}", t.elapsed());

    // The first VAD segment of the bench (0.358-15.772 s, plus the 0.5 s preroll), fed in 0.1 s
    // chunks like the caption pipeline.
    let audio = wav("data/136_5min.wav", 0.0, 15.772);
    let mut stream = rec.stream().unwrap();
    let mut texts = Vec::new();
    let t = Instant::now();
    for chunk in audio.chunks(SR / 10) {
        let text = stream.accept(chunk).unwrap();
        if texts.last() != Some(&text) {
            texts.push(text);
        }
    }
    let last = stream.finish().unwrap();
    let took = t.elapsed();
    eprintln!("Nemotron 15.8 s: {took:?}, RTF {:.3}, {} updates: {last}", took.as_secs_f64() / 15.772, texts.len());
    assert!(texts.len() > 5, "partials grow chunk by chunk: {texts:?}");
    // Same as pip sherpa-onnx 2.0.4 (asr-bench/results/st-cmp-ja-A-t4.json), minus the spaces it
    // leaves after full-width punctuation.
    assert!(last.starts_with("深堀の第百三十六回です。今日ですね、今井さんを"), "{last}");
    assert!(last.ends_with("いかでしょうか"), "{last}");
    assert_eq!(stream.finish().unwrap(), last, "finish is idempotent");
    assert!(stream.accept(&audio[..10]).is_err());
    // Whole-buffer recognition is one stream with LEAD_PADDING_SECONDS of silence first.
    let mut padded = vec![0.0f32; (LEAD_PADDING_SECONDS * SR as f32) as usize];
    padded.extend_from_slice(&audio);
    let mut stream = rec.stream().unwrap();
    for chunk in padded.chunks(SR / 10) {
        stream.accept(chunk).unwrap();
    }
    let whole = stream.finish().unwrap();
    let transcriber: &dyn OfflineTranscriber = &rec;
    assert!(transcriber.is_streaming());
    assert_eq!(transcriber.transcribe(&audio).unwrap(), whole);
    assert!(whole.starts_with("深堀の第百三十六回です。今日ですね、今井さんを"), "{whole}");
    assert_eq!(rec.transcribe(&[]).unwrap(), "");

    // Hotwords: modified beam search, terms spelled character by character.
    let biased = OnlineRecognizer::new(&rt, &nemotron(true)).unwrap();
    assert!(biased.uses_hotwords());
    assert_eq!(biased.set_hotwords(&["深掘りFM", "今井智章 :2", "GitHub"]), 5);
    let text = biased.transcribe(&audio).unwrap();
    eprintln!("Nemotron + hotwords: {text}");
    // The model writes the Latin letters in lower case; the lower-case spelling is what matches.
    assert!(text.to_lowercase().contains("深掘りfm"), "{text}");
    assert_eq!(rec.set_hotwords(&["x"]), 0, "a greedy recognizer has no hotwords");
}

#[test]
fn nemotron_decodes_streams_concurrently_from_two_threads() {
    skip_unless_real!();
    let rec = Arc::new(OnlineRecognizer::new(&runtime(), &nemotron(false)).unwrap());
    let audio = Arc::new(wav("data/136_5min.wav", 2.0, 12.0));
    let expected = rec.transcribe(&audio).unwrap();
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let (rec, audio) = (rec.clone(), audio.clone());
            std::thread::spawn(move || rec.transcribe(&audio).unwrap())
        })
        .collect();
    for h in handles {
        assert_eq!(h.join().unwrap(), expected);
    }
}

/// Nemotron Speech Streaming EN 0.6B 560 ms (the app's English model): no language option and
/// hotwords cut by its BPE merges.
fn nemotron_en(hotwords: bool) -> OnlineModelConfig {
    let dir = bench("streaming/models/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25");
    let mut cfg = OnlineModelConfig::new(
        dir.join("encoder.int8.onnx"),
        dir.join("decoder.int8.onnx"),
        dir.join("joiner.int8.onnx"),
        dir.join("tokens.txt"),
        4,
    );
    cfg.hotwords = hotwords;
    cfg.hotword_spelling = HotwordSpelling::BpeMerges;
    cfg
}

/// X-ASR zh-en streaming 160 ms (the app's Chinese model): a Zipformer, so no language option and
/// hotwords cut into its `▁`-marked pieces.
fn xasr_zh(hotwords: bool) -> OnlineModelConfig {
    let dir = bench("streaming/models/sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05");
    let mut cfg = OnlineModelConfig::new(
        dir.join("encoder.int8.onnx"),
        dir.join("decoder.onnx"),
        dir.join("joiner.int8.onnx"),
        dir.join("tokens.txt"),
        4,
    );
    cfg.hotwords = hotwords;
    cfg
}

#[test]
fn nemotron_en_streams_english_and_decodes_hotwords() {
    skip_unless_real!();
    let rt = runtime();
    let t = Instant::now();
    let greedy = OnlineRecognizer::new(&rt, &nemotron_en(false)).unwrap();
    eprintln!("Nemotron EN load: {:?}", t.elapsed());
    assert!(!greedy.uses_hotwords());
    assert_eq!(greedy.set_hotwords(&["Soyuz"]), 0, "a greedy recognizer ignores hotwords");
    // 0-17 s: the show's opening line (asr-bench/data/en_5min.wav), in 100 ms chunks.
    let intro = wav("data/en_5min.wav", 0.0, 17.0);
    let mut stream = greedy.stream().unwrap();
    let mut updates = Vec::new();
    for chunk in intro.chunks(SR / 10) {
        let now = stream.accept(chunk).unwrap();
        if updates.last() != Some(&now) {
            updates.push(now);
        }
    }
    let streamed = stream.finish().unwrap();
    let t = Instant::now();
    let text = greedy.transcribe(&intro).unwrap();
    eprintln!("Nemotron EN 17 s: {:?}, {} updates: {text}", t.elapsed(), updates.len());
    assert!(updates.len() > 5, "the text grows while it is spoken: {updates:?}");
    for t in [&streamed, &text] {
        assert!(t.contains("podcast") && t.contains("NASA"), "{t}");
        assert!(t.starts_with("Houston"), "punctuation and casing: {t}");
    }

    // 53.2-71.9 s: "...at the Brigham and Women's Hospital...".
    let hospital = wav("data/en_5min.wav", 53.2, 71.9);
    let beam = OnlineRecognizer::new(&rt, &nemotron_en(true)).unwrap();
    assert!(beam.uses_hotwords());
    let unbiased = beam.transcribe(&hospital).unwrap();
    // "空间站" has characters no English piece covers: skipped, so the rest still applies.
    let sequences = beam.set_hotwords(&["Brigham", "Dana Farber :2.0", "Kubernetes", "空间站"]);
    // As written, lower case and capitalised: 2 + 3 ("Dana farber") + 2.
    assert_eq!(sequences, 7);
    let t = Instant::now();
    let biased = beam.transcribe(&hospital).unwrap();
    eprintln!("Nemotron EN beam: {unbiased}\nNemotron EN beam + hotwords ({:?}): {biased}", t.elapsed());
    assert!(biased.contains("Brigham and Women"), "{biased}");
    assert!(!biased.contains("Kubernetes"), "an unrelated hotword is not inserted: {biased}");
    assert!(biased.contains("Boston"), "the rest of the segment is kept: {biased}");
    beam.set_hotwords::<&str>(&[]);
    assert_eq!(beam.transcribe(&hospital).unwrap(), unbiased, "clearing the list restores plain beam search");
}

#[test]
fn xasr_recognizes_chinese_with_punctuation_and_decodes_hotwords() {
    skip_unless_real!();
    let rt = runtime();
    let t = Instant::now();
    let greedy = OnlineRecognizer::new(&rt, &xasr_zh(false)).unwrap();
    eprintln!("X-ASR streaming load: {:?}", t.elapsed());
    // AISHELL-4 meeting clip, first segment: "其实有好多的老年人，他们是……出门儿是特别不方便的".
    let audio = wav("data/zh_meeting_5min.wav", 0.0, 14.0);
    let t = Instant::now();
    let text = greedy.transcribe(&audio).unwrap();
    eprintln!("X-ASR streaming 14 s: {:?}: {text}", t.elapsed());
    assert!(text.contains("老年人") && text.contains("不方便"), "{text}");
    assert!(text.contains('，') || text.contains('。'), "punctuation: {text}");

    // Fed in 100 ms chunks the way the caption pipeline does it, the text grows while it is spoken.
    let mut stream = greedy.stream().unwrap();
    let mut updates = Vec::new();
    for chunk in audio.chunks(1_600) {
        let now = stream.accept(chunk).unwrap();
        if updates.last() != Some(&now) {
            updates.push(now);
        }
    }
    let last = stream.finish().unwrap();
    eprintln!("X-ASR streaming: {} updates", updates.len());
    assert!(updates.len() > 10, "{updates:?}");
    assert!(last.contains("老年人"), "{last}");

    let beam = OnlineRecognizer::new(&rt, &xasr_zh(true)).unwrap();
    let sequences = beam.set_hotwords(&["老年人", "订菜 :2.0", "量子纠缠"]);
    assert_eq!(sequences, 3, "one sequence per Chinese term (▁-marked characters)");
    let biased = beam.transcribe(&audio).unwrap();
    eprintln!("X-ASR beam + hotwords: {biased}");
    assert!(biased.contains("老年人"), "{biased}");
    assert!(!biased.contains("量子纠缠"), "{biased}");
}

#[test]
fn missing_model_is_reported() {
    skip_unless_real!();
    let cfg = OnlineModelConfig { encoder: bench("nope.onnx"), ..nemotron(false) };
    let err = OnlineRecognizer::new(&runtime(), &cfg).err().unwrap();
    assert_eq!(err.code(), "model_not_found");
}

fn run_vad(vad: &mut SileroVad, audio: &[f32], chunk: usize) -> Vec<SpeechSegment> {
    let mut segments = Vec::new();
    for piece in audio.chunks(chunk) {
        vad.accept(piece);
        while let Some(s) = vad.pop() {
            segments.push(s);
        }
    }
    vad.flush();
    while let Some(s) = vad.pop() {
        segments.push(s);
    }
    segments
}

#[test]
fn vad_finds_ordered_segments() {
    skip_unless_real!();
    let t = Instant::now();
    let mut vad = SileroVad::new(&runtime(), &vad_config()).unwrap();
    eprintln!("VAD load: {:?}", t.elapsed());
    let audio = wav("data/136_5min.wav", 0.0, 60.0);
    let t = Instant::now();
    let segments = run_vad(&mut vad, &audio, SR / 10);
    eprintln!("VAD 60 s: {:?}", t.elapsed());
    for s in &segments {
        eprintln!(
            "  {:7.3} .. {:7.3}",
            s.start.as_secs_f64(),
            s.end().as_secs_f64()
        );
    }
    assert!(segments.len() >= 4, "{} segments", segments.len());
    assert_eq!(vad.samples_fed(), audio.len() as u64);
    for pair in segments.windows(2) {
        assert!(pair[1].start > pair[0].start);
        assert!(
            pair[1].start + Duration::from_millis(600) >= pair[0].end(),
            "overlap"
        );
    }
    for s in &segments {
        assert!(s.end() <= Duration::from_secs(60) + Duration::from_millis(50));
        assert!(
            s.samples.len() >= SR / 4 && s.samples.len() <= SR * 16,
            "length {}",
            s.samples.len()
        );
    }
    // The first speech starts within the first second (asr-bench reference: 0.358 s).
    assert!(segments[0].start < Duration::from_secs(1));
    assert!(!vad.is_speech());

    // Feeding in large chunks gives the same segmentation (accept() works window by window).
    let mut vad2 = SileroVad::new(&runtime(), &vad_config()).unwrap();
    let again = run_vad(&mut vad2, &audio, SR * 7);
    assert_eq!(
        again.iter().map(|s| s.start).collect::<Vec<_>>(),
        segments.iter().map(|s| s.start).collect::<Vec<_>>()
    );

    // Three minutes is well past the 60 s circular buffer. Segment starts stay absolute
    // (sherpa's head/tail are int64 and are not reset), so speech late in the file is not
    // reported near t = 0.
    let mut vad_long = SileroVad::new(&runtime(), &vad_config()).unwrap();
    let long = wav("data/136_5min.wav", 0.0, 180.0);
    let t = Instant::now();
    let long_segments = run_vad(&mut vad_long, &long, SR);
    let last = long_segments
        .last()
        .map(|s| s.start.as_secs_f64())
        .unwrap_or(0.0);
    let longest = long_segments
        .iter()
        .map(|s| s.samples.len())
        .max()
        .unwrap_or(0);
    eprintln!(
        "VAD 180 s: {:?}, {} segments, last start {last:.3}, longest {:.2} s",
        t.elapsed(),
        long_segments.len(),
        longest as f64 / SR as f64
    );
    assert!(
        long_segments.len() > segments.len(),
        "longer audio yields more segments"
    );
    assert!(
        long_segments
            .iter()
            .any(|s| s.start > Duration::from_secs(90)),
        "start stayed absolute past the buffer: last {last:.3}"
    );
    assert_eq!(vad_long.samples_fed(), long.len() as u64);
    let fully_inside = |segs: &[SpeechSegment]| {
        segs.iter()
            .filter(|s| s.end() < Duration::from_secs(55))
            .map(|s| s.start)
            .collect::<Vec<_>>()
    };
    assert_eq!(fully_inside(&long_segments), fully_inside(&segments));
    for pair in long_segments.windows(2) {
        assert!(pair[1].start > pair[0].start);
        assert!(
            pair[1].start + Duration::from_millis(600) >= pair[0].end(),
            "overlap"
        );
    }
    for s in &long_segments {
        assert!(s.end() <= Duration::from_secs(180) + Duration::from_millis(50));
        // max_speech_duration only raises the threshold; a returned segment cannot exceed the
        // 60 s circular buffer the samples were copied from.
        assert!(s.samples.len() <= SR * 60, "length {}", s.samples.len());
        assert!(s.samples.len() >= SR / 4, "length {}", s.samples.len());
    }
}

#[test]
fn speaker_embeddings_separate_host_and_guest() {
    skip_unless_real!();
    let t = Instant::now();
    let embedder = SpeakerEmbedder::new(&runtime(), &speaker_model()).unwrap();
    eprintln!(
        "speaker model load: {:?}, dim {}",
        t.elapsed(),
        embedder.dim()
    );
    assert_eq!(embedder.dim(), 192);

    // en_5min.wav: the host Dane reads the intro alone until ~77 s; the guest Chris answers at
    // 126.6-136.1 s and 137-150.8 s (asr-bench/data/segments_en.json + en_reference_5min.txt).
    let trait_obj: &dyn kiku_speech::SpeakerEmbedder = &embedder;
    let t = Instant::now();
    let dane_a = trait_obj
        .embed(&wav("data/en_5min.wav", 25.0, 33.0))
        .unwrap();
    eprintln!("embedding of 8 s: {:?}", t.elapsed());
    let dane_b = embedder
        .embed(&wav("data/en_5min.wav", 36.0, 50.0))
        .unwrap();
    let chris_a = embedder
        .embed(&wav("data/en_5min.wav", 127.0, 135.0))
        .unwrap();
    let chris_b = embedder
        .embed(&wav("data/en_5min.wav", 138.0, 150.0))
        .unwrap();

    let same_dane = cosine_similarity(&dane_a, &dane_b);
    let same_chris = cosine_similarity(&chris_a, &chris_b);
    let diff = [
        cosine_similarity(&dane_a, &chris_a),
        cosine_similarity(&dane_a, &chris_b),
        cosine_similarity(&dane_b, &chris_a),
        cosine_similarity(&dane_b, &chris_b),
    ];
    eprintln!("same speaker: dane {same_dane:.3}, chris {same_chris:.3}; different: {diff:.3?}");
    let max_diff = diff.iter().copied().fold(f32::MIN, f32::max);
    assert!(
        same_dane.min(same_chris) > max_diff + 0.15,
        "same {same_dane}/{same_chris} vs diff {max_diff}"
    );
    assert!(same_dane > 0.7 && same_chris > 0.7);

    // Too short / silent input fails instead of returning NaNs.
    assert_eq!(embedder.embed(&[]).unwrap_err().code(), "embedding_failed");
    assert_eq!(
        embedder.embed(&[0.0; 100]).unwrap_err().code(),
        "embedding_failed"
    );
}
