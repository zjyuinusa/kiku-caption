//! Real Supertonic engine. Skipped unless `KIKU_SHERPA_REAL=1`; model files: `KIKU_TTS_MODEL`.

use kiku_sherpa::SherpaRuntime;
use kiku_voice::pipeline::Synthesize;
use kiku_voice::supertonic::SupertonicEngine;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// An abandoned sentence must not hold up the next one.
#[tokio::test(flavor = "multi_thread")]
async fn dropping_a_request_frees_the_engine() {
    if !std::env::var("KIKU_SHERPA_REAL").is_ok_and(|v| v == "1") {
        return;
    }
    let model = PathBuf::from(std::env::var_os("KIKU_TTS_MODEL").expect("KIKU_TTS_MODEL"));
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap();
    let runtime = Arc::new(SherpaRuntime::load(&SherpaRuntime::default_dir(&repo)).expect("runtime"));
    let engine = SupertonicEngine::start(runtime, model).expect("engine");
    engine.synthesize("Ready.", "en").await.expect("warm-up");

    let long = "This sentence belongs to a long passage that nobody will hear. ".repeat(40);
    let t = Instant::now();
    assert!(tokio::time::timeout(Duration::from_millis(300), engine.synthesize(&long, "en")).await.is_err());
    let wav = engine.synthesize("Next sentence.", "en").await.expect("next");
    eprintln!("next sentence ready {:?} after the abandoned one started", t.elapsed());
    assert!(wav.len() > 1000);
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
}
