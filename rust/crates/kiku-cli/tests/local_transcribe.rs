//! Real local transcription of the first 30 s of the Japanese bench clip.
//! Skipped unless `KIKU_SHERPA_REAL=1`. Needs `tools/sherpa-onnx` and the asr-bench assets
//! (`KIKU_SHERPA_REPO` points at the checkout that holds them). The Nemotron files of
//! `asr-bench/streaming/models/` are linked into a temporary model directory in the app's layout.

use kiku_speech::write_test_wav;
use kiku_speech::read_pcm16_mono;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

fn enabled() -> bool {
    std::env::var("KIKU_SHERPA_REAL").is_ok_and(|v| v == "1")
}

fn repo() -> PathBuf {
    match std::env::var_os("KIKU_SHERPA_REPO") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap(),
    }
}

/// `<models>/nemotron-3.5-asr-streaming-0.6b-560ms-int8/` as the catalog installs it, hard-linked
/// (or copied) from the bench download.
fn catalog_model_dir(root: &Path, models: &Path) {
    let bench = root.join(
        "asr-bench/streaming/models/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11",
    );
    let target = models.join("nemotron-3.5-asr-streaming-0.6b-560ms-int8");
    std::fs::create_dir_all(&target).unwrap();
    for name in ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"] {
        let (from, to) = (bench.join(name), target.join(name));
        if std::fs::hard_link(&from, &to).is_err() {
            std::fs::copy(&from, &to).unwrap_or_else(|e| panic!("copy {}: {e}", from.display()));
        }
    }
}

/// `kiku-cli` built beside this test. `CARGO_BIN_EXE_*` is not set for this
/// target, so walk up from the test executable until the binary appears
/// (`target/debug/kiku-cli.exe`, including when the harness lives under `build/`).
fn cli_exe() -> PathBuf {
    if let Some(path) = option_env!("CARGO_BIN_EXE_kiku_cli") {
        return PathBuf::from(path);
    }
    let name = if cfg!(windows) {
        "kiku-cli.exe"
    } else {
        "kiku-cli"
    };
    let mut dir = std::env::current_exe().expect("current_exe");
    for _ in 0..8 {
        dir.pop();
        let candidate = dir.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!(
        "kiku-cli binary not found above {}",
        std::env::current_exe().expect("current_exe").display()
    );
}

#[test]
fn transcribe_local_on_the_first_30_seconds() {
    let cli = cli_exe();
    if !enabled() {
        eprintln!("skipped: set KIKU_SHERPA_REAL=1 ({})", cli.display());
        return;
    }
    let root = repo();
    let src = root.join("asr-bench/data/136_5min.wav");
    let pcm = read_pcm16_mono(&src).unwrap_or_else(|e| panic!("read {}: {e}", src.display()));
    let samples = (16_000 * 30).min(pcm.len());
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("clip30.wav");
    write_test_wav(&wav, &pcm[..samples]).unwrap();

    let models = dir.path().join("models");
    catalog_model_dir(&root, &models);
    let started = Instant::now();
    let output = Command::new(&cli)
        .arg("--model-dir")
        .arg(&models)
        .arg("transcribe")
        .arg(&wav)
        // The bench holds the streaming model's files (the default is the offline Parakeet CTC).
        .args(["--mode", "local", "--language", "ja", "--format", "txt", "--local-model", "streaming"])
        .arg("--runtime-dir")
        .arg(root.join("tools/sherpa-onnx"))
        .arg("--vad")
        .arg(root.join("asr-bench/common/silero_vad.onnx"))
        .arg("--speaker-model")
        .arg(root.join("asr-bench/speaker/3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx"))
        .output()
        .expect("spawn kiku-cli");
    let elapsed = started.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "status {:?}\nstderr:\n{stderr}\nstdout:\n{stdout}",
        output.status
    );
    assert!(stderr.contains("progress"), "{stderr}");
    assert!(stderr.contains("done"), "{stderr}");
    assert!(stdout.contains("[S"), "expected a speaker label:\n{stdout}");
    assert!(
        stdout.lines().any(|line| line.starts_with("[00:")),
        "{stdout}"
    );
    eprintln!(
        "real transcribe {:.1}s\nstderr:\n{stderr}\n--- stdout ---\n{stdout}",
        elapsed.as_secs_f64()
    );
}
