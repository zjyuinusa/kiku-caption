//! Real decodes of public samples through the catalog and the shared loader. For each
//! `model:language` pair it prints the text beside the reference, the character error rate, the
//! real-time factor and the peak memory of the process (run one model per process for that).
//!
//! ```text
//! KIKU_DECODE_MODELS=<model dir in catalog layout> KIKU_DECODE_SAMPLES=<dir of <lang>.wav + <lang>.txt>
//! KIKU_DECODE_CASES=whisper-tiny:ja,en,zh;tinyasr-fr-de:fr,de
//! cargo test -p kiku-cli --lib real_decode -- --ignored --nocapture
//! ```
//! `KIKU_DECODE_RUNTIME` overrides `tools/sherpa-onnx`; `KIKU_NUM_THREADS` sets the threads.

use super::*;
use std::time::Instant;

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn samples(path: &Path) -> Vec<f32> {
    crate::wav::load_wav(path).unwrap().into_iter().map(|s| f32::from(s) / 32768.0).collect()
}

fn normalized(text: &str) -> Vec<char> {
    text.chars()
        .filter(|c| c.is_alphanumeric() || kiku_core::lang::is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

fn error_rate(reference: &str, hypothesis: &str) -> f64 {
    let (r, h) = (normalized(reference), normalized(hypothesis));
    let mut row: Vec<usize> = (0..=h.len()).collect();
    for (i, a) in r.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, b) in h.iter().enumerate() {
            let next = (diagonal + usize::from(a != b)).min(row[j] + 1).min(row[j + 1] + 1);
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[h.len()] as f64 / r.len().max(1) as f64
}

/// Peak working set of this process in MiB.
#[cfg(windows)]
fn peak_mib() -> f64 {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        rest: [usize; 7],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: *mut std::ffi::c_void, counters: *mut Counters, cb: u32) -> i32;
    }
    let cb = size_of::<Counters>() as u32;
    let mut counters = Counters { cb, ..Default::default() };
    // SAFETY: the pseudo handle of this process and a buffer of the stated size.
    unsafe { K32GetProcessMemoryInfo(windows_sys::Win32::System::Threading::GetCurrentProcess(), &mut counters, cb) };
    counters.peak_working_set as f64 / (1024.0 * 1024.0)
}

#[cfg(not(windows))]
fn peak_mib() -> f64 {
    0.0
}

#[test]
fn error_rate_ignores_case_and_punctuation() {
    assert_eq!(error_rate("Hello, world!", "hello world"), 0.0);
    assert_eq!(error_rate("abcd", "abxd"), 0.25);
    assert_eq!(error_rate("हिन्दी", ""), 1.0);
}

#[test]
#[ignore = "needs downloaded models and samples"]
fn decodes_public_samples() {
    let runtime_dir = std::env::var_os("KIKU_DECODE_RUNTIME")
        .map(PathBuf::from)
        .unwrap_or_else(|| SherpaRuntime::default_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")));
    let runtime = SherpaRuntime::load(&runtime_dir).unwrap();
    let model_dir = PathBuf::from(var("KIKU_DECODE_MODELS"));
    let dir = PathBuf::from(var("KIKU_DECODE_SAMPLES"));
    let no_hotwords = LocalHotwords { file: None, score: None };
    let mut failed = Vec::new();
    for case in var("KIKU_DECODE_CASES").split(';').filter(|c| !c.is_empty()) {
        let (id, languages) = case.split_once(':').expect("model:lang,lang");
        let models = LocalModels { model_dir: model_dir.clone(), choice: Some(id.into()) };
        for language in languages.split(',') {
            let audio = samples(&dir.join(format!("{language}.wav")));
            let reference = std::fs::read_to_string(dir.join(format!("{language}.txt"))).unwrap();
            let started = Instant::now();
            let model = match local_transcriber(&runtime, &models, language, &no_hotwords) {
                Ok(model) => model,
                Err(e) => {
                    println!("FAILED\t{id}\t{language}\t{e}");
                    failed.push(format!("{id}:{language}"));
                    continue;
                }
            };
            let load = started.elapsed().as_secs_f64();
            let started = Instant::now();
            let text = model.transcribe(&audio).unwrap();
            let seconds = audio.len() as f64 / 16000.0;
            let rtf = started.elapsed().as_secs_f64() / seconds;
            let cer = error_rate(&reference, &text);
            println!(
                "DECODE\t{id}\t{language}\taudio={seconds:.1}\tload={load:.1}\trtf={rtf:.3}\tcer={cer:.2}\tpeak_mib={:.0}\t{}\t{}",
                peak_mib(),
                text.replace(['\n', '\t'], " "),
                reference.trim()
            );
            if text.trim().is_empty() || cer > 0.8 {
                failed.push(format!("{id}:{language}"));
            }
            if id.starts_with("whisper") && std::env::var_os("KIKU_DECODE_LONG").is_some() {
                // Over 30 s: the clip, then quiet, then the clip again. The tail must survive.
                let mut long = audio.clone();
                long.extend(std::iter::repeat(0.0).take(16000 * 12));
                long.extend_from_slice(&audio);
                let whole = model.transcribe(&long).unwrap();
                let ratio = normalized(&whole).len() as f64 / (normalized(&text).len() * 2).max(1) as f64;
                println!("LONG\t{id}\t{language}\taudio={:.1}\tlength_ratio={ratio:.2}\t{whole}", long.len() as f64 / 16000.0);
                if ratio < 0.7 {
                    failed.push(format!("{id}:{language}:long"));
                }
                let silence = model.transcribe(&vec![0.0; 16000 * 3]).unwrap();
                assert!(silence.is_empty(), "silence gave {silence:?}");
            }
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}
