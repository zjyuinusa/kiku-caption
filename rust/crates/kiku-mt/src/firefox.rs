//! Firefox (Bergamot) translation: runs Mozilla's intgemm models natively through the vendored
//! `fxtranslate` engine. A pair that has no direct model goes through English when both legs
//! exist; anything else is reported as an unsupported pair (the original caption stays).
//!
//! Models are loaded lazily on a dedicated worker thread, one engine per pair actually used by
//! the language pairs translated so far. `fxtranslate::Engine` owns C++ SIMD buffers and stays on
//! the thread that created it.

use crate::error::MtError;
use crate::engine::TranslateStats;
use fxtranslate::engine::Engine;
use fxtranslate::shortlist::Shortlist;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

/// Pair codes shipped by Firefox Translations for the languages this app translates.
/// `zh` is the official `zh-Hans` model; the pair code is simply the two language codes.
const DIRECT_PAIRS: [(&str, &str); 7] = [
    ("ja", "en"),
    ("zh", "en"),
    ("en", "zh"),
    ("en", "ja"),
    ("fr", "en"),
    ("de", "en"),
    ("ko", "en"),
];

/// Queue depth shared with the M2M100 worker: captions never wait on the model.
const QUEUE: usize = 4;

struct Job {
    text: String,
    src: String,
    tgt: String,
    reply: mpsc::Sender<Result<TranslateStats, MtError>>,
}

pub struct FirefoxWorker {
    tx: SyncSender<Job>,
    dir: PathBuf,
    _thread: JoinHandle<()>,
}

impl FirefoxWorker {
    /// Checks the model folder and starts the worker thread. The engine comes up on the first
    /// translation, and only the pair(s) that sentence needs are loaded.
    pub fn start(dir: PathBuf) -> Result<Self, MtError> {
        if !dir.is_dir() {
            return Err(MtError::ModelMissing(dir));
        }
        if !cpu_supports_simd() {
            return Err(MtError::Runtime(format!(
                "this CPU lacks the SIMD instructions the Firefox model needs ({})",
                required_simd()
            )));
        }
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let thread_dir = dir.clone();
        let thread = thread::Builder::new()
            .name("kiku-fx-mt".into())
            .spawn(move || run(rx, thread_dir))
            .map_err(|e| MtError::Runtime(e.to_string()))?;
        Ok(Self { tx, dir, _thread: thread })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn translate(&self, text: &str, src: &str, tgt: &str) -> Result<TranslateStats, MtError> {
        self.enqueue(text, src, tgt, false)
    }

    /// Same as [`Self::translate`], but waits for a free queue slot (CLI measurements, tests).
    pub fn translate_wait(&self, text: &str, src: &str, tgt: &str) -> Result<TranslateStats, MtError> {
        self.enqueue(text, src, tgt, true)
    }

    fn enqueue(&self, text: &str, src: &str, tgt: &str, wait: bool) -> Result<TranslateStats, MtError> {
        let (reply, rx) = mpsc::channel();
        let job = Job { text: text.to_string(), src: src.to_string(), tgt: tgt.to_string(), reply };
        if wait {
            self.tx.send(job).map_err(|_| MtError::Translate("worker stopped".into()))?;
        } else {
            match self.tx.try_send(job) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => return Err(MtError::Dropped),
                Err(TrySendError::Disconnected(_)) => return Err(MtError::Translate("worker stopped".into())),
            }
        }
        rx.recv().map_err(|_| MtError::Translate("worker stopped".into()))?
    }
}

/// The x86_64 build compiles the C++ SIMD shim with `-mavx2` and the aarch64 build with i8mm;
/// calling it on a CPU without those instructions would be an illegal instruction, so check
/// before the first call. Other targets get the crate's scalar kernel, which runs everywhere.
fn cpu_supports_simd() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2")
    }
    #[cfg(target_arch = "aarch64")]
    {
        std::arch::is_aarch64_feature_detected!("i8mm")
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        true
    }
}

fn required_simd() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    {
        "AVX2"
    }
    #[cfg(target_arch = "aarch64")]
    {
        "i8mm"
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        "scalar"
    }
}

/// The kernel the vendored engine was compiled with (`avx2`, `i8mm+neon64` or `scalar`).
pub fn engine_backend() -> &'static str {
    fxtranslate::gemm::backend()
}

/// Maps an app language code to the Firefox code, or `None` when Firefox has no model for it.
fn fx_lang(lang: &str) -> Option<&'static str> {
    match kiku_core::local_language(lang)? {
        "zh" => Some("zh"),
        "en" => Some("en"),
        "ja" => Some("ja"),
        "ko" => Some("ko"),
        "fr" => Some("fr"),
        "de" => Some("de"),
        _ => None,
    }
}

fn direct_pair(src: &str, tgt: &str) -> Option<(&'static str, &'static str)> {
    DIRECT_PAIRS.iter().copied().find(|(s, t)| *s == src && *t == tgt)
}

/// One leg (`src->tgt`) or two legs through English (`src->en`, `en->tgt`); `None` when no model
/// exists for the pair. Cantonese (`yue`) and every language Firefox has no model for is `None`.
fn route(src: &str, tgt: &str) -> Option<Vec<(&'static str, &'static str)>> {
    let src = fx_lang(src)?;
    let tgt = fx_lang(tgt)?;
    if src == tgt {
        return Some(Vec::new());
    }
    if direct_pair(src, tgt).is_some() {
        return Some(vec![(src, tgt)]);
    }
    if src != "en" && tgt != "en" && direct_pair(src, "en").is_some() && direct_pair("en", tgt).is_some() {
        return Some(vec![(src, "en"), ("en", tgt)]);
    }
    None
}

fn pair_code(src: &str, tgt: &str) -> String {
    format!("{src}{tgt}")
}

/// The files of one model pair inside the flat model folder.
struct PairFiles {
    model: PathBuf,
    lex: PathBuf,
    src_vocab: PathBuf,
    trg_vocab: PathBuf,
}

/// Characters that appear in Traditional Chinese but not in the Simplified script. The Firefox
/// `zh-Hans` model was trained on Simplified text only: Traditional input decodes to byte-fallback
/// garbage and loops, so such captions are refused and the original text stays.
const TRADITIONAL_ONLY: &str = "這個們說時問國學會對為與從進來過還麼點開關電話語資週歲體發現實際應該讓給聽讀寫買賣書東臺灣產業經濟總統選舉黨軍戰爭係於後裡麵飯館醫藥號碼數據處與請確認資會議題樣種義務員單價錢銀網絡機構團隊領導報張";

/// A caption counts as Traditional Chinese when Traditional-only characters are a real share of
/// its Han text: at least 2 of them AND at least 20% of all Han characters. Real Traditional
/// sentences are usually well above 30% and short ones like 「會議開始」 are 75%, while a
/// Simplified caption that quotes one Traditional name (1 of a dozen Han) or contains a line
/// break stays Simplified. The Firefox model is zh-Hans only: Traditional input decodes to
/// byte-fallback garbage and loops, so such captions are refused and the original text stays.
fn looks_traditional(text: &str) -> bool {
    let mut han = 0usize;
    let mut traditional = 0usize;
    for c in text.chars() {
        if matches!(c, '\u{4E00}'..='\u{9FFF}') {
            han += 1;
            if TRADITIONAL_ONLY.contains(c) {
                traditional += 1;
            }
        }
    }
    traditional >= 2 && traditional * 5 >= han
}

fn pair_files(dir: &Path, src: &str, tgt: &str) -> Option<PairFiles> {
    let code = pair_code(src, tgt);
    let model = dir.join(format!("model.{code}.intgemm.alphas.bin"));
    let lex = dir.join(format!("lex.50.50.{code}.s2t.bin"));
    let shared = dir.join(format!("vocab.{code}.spm"));
    let split_src = dir.join(format!("srcvocab.{code}.spm"));
    let split_trg = dir.join(format!("trgvocab.{code}.spm"));
    let all = |paths: &[&PathBuf]| paths.iter().all(|p| p.is_file());
    let (src_vocab, trg_vocab) = if shared.is_file() {
        (shared.clone(), shared)
    } else {
        (split_src, split_trg)
    };
    all(&[&model, &lex, &src_vocab, &trg_vocab]).then_some(PairFiles { model, lex, src_vocab, trg_vocab })
}

fn load_engine(dir: &Path, src: &str, tgt: &str) -> Result<Engine, MtError> {
    let files = pair_files(dir, src, tgt).ok_or_else(|| MtError::Load(format!("Firefox model files for {src}->{tgt} are missing")))?;
    let engine = Engine::load_mmapped(&files.model, &files.src_vocab, &files.trg_vocab).map_err(MtError::Load)?;
    let shortlist = Shortlist::load(&files.lex).map_err(|e| MtError::Load(format!("shortlist: {e}")))?;
    Ok(engine.with_shortlist(shortlist))
}

/// Loads the pair engines lazily and translates on the worker thread.
struct Loaded {
    dir: PathBuf,
    engines: HashMap<(&'static str, &'static str), Engine>,
}

impl Loaded {
    fn engine(&mut self, src: &'static str, tgt: &'static str) -> Result<&Engine, MtError> {
        if !self.engines.contains_key(&(src, tgt)) {
            let started = Instant::now();
            let engine = load_engine(&self.dir, src, tgt)?;
            tracing::info!(src, tgt, ms = started.elapsed().as_millis() as u64, "loaded Firefox translation pair");
            self.engines.insert((src, tgt), engine);
        }
        Ok(self.engines.get(&(src, tgt)).expect("just inserted"))
    }

    fn translate(&mut self, text: &str, src: &str, tgt: &str) -> Result<String, MtError> {
        if text.trim().is_empty() {
            return Ok(String::new());
        }
        let legs = route(src, tgt).ok_or_else(|| MtError::UnsupportedPair(format!("{src}->{tgt}")))?;
        if legs.is_empty() {
            return Ok(text.to_string());
        }
        if fx_lang(src) == Some("zh") && looks_traditional(text) {
            return Err(MtError::TraditionalChinese(format!("{src}->{tgt}")));
        }
        let mut current = text.to_string();
        for (s, t) in legs {
            let engine = self.engine(s, t)?;
            current = engine.translate_long(&current);
            if current.trim().is_empty() {
                return Ok(String::new());
            }
        }
        Ok(current.trim().to_string())
    }
}

fn run(rx: Receiver<Job>, dir: PathBuf) {
    let mut loaded = Loaded { dir, engines: HashMap::new() };
    while let Ok(job) = rx.recv() {
        let started = Instant::now();
        let result = match loaded.translate(&job.text, &job.src, &job.tgt) {
            Ok(text) => Ok(TranslateStats { text, millis: started.elapsed().as_millis() }),
            Err(e) => Err(e),
        };
        let _ = job.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_pairs_are_used_before_the_english_route() {
        assert_eq!(route("ja", "en"), Some(vec![("ja", "en")]));
        assert_eq!(route("en", "zh"), Some(vec![("en", "zh")]));
        assert_eq!(route("zh", "en"), Some(vec![("zh", "en")]));
        assert_eq!(route("en", "ja"), Some(vec![("en", "ja")]));
        assert_eq!(route("ko", "en"), Some(vec![("ko", "en")]));
        assert_eq!(route("fr", "en"), Some(vec![("fr", "en")]));
        assert_eq!(route("de", "en"), Some(vec![("de", "en")]));
        assert_eq!(route("ja", "zh"), Some(vec![("ja", "en"), ("en", "zh")]));
        assert_eq!(route("zh", "ja"), Some(vec![("zh", "en"), ("en", "ja")]));
        assert_eq!(route("ko", "zh"), Some(vec![("ko", "en"), ("en", "zh")]));
        assert_eq!(route("fr", "zh"), Some(vec![("fr", "en"), ("en", "zh")]));
        assert_eq!(route("de", "ja"), Some(vec![("de", "en"), ("en", "ja")]));
        assert_eq!(route("ja-JP", "zh-CN"), Some(vec![("ja", "en"), ("en", "zh")]));
    }

    #[test]
    fn pairs_without_a_model_are_reported_not_guessed() {
        assert_eq!(route("yue", "zh"), None);
        assert_eq!(route("es", "en"), None);
        assert_eq!(route("en", "ko"), None);
        assert_eq!(route("fr", "de"), None);
        assert_eq!(route("zh", "ko"), None);
        assert_eq!(route("ru", "en"), None);
        assert_eq!(route("ja", "ja"), Some(vec![]));
    }

    /// Confirms the fast int8 GEMM kernel is live rather than the silent scalar fallback.
    #[test]
    fn the_expected_simd_kernel_is_compiled_in() {
        #[cfg(target_arch = "x86_64")]
        assert_eq!(engine_backend(), "avx2");
        #[cfg(target_arch = "aarch64")]
        assert!(engine_backend().starts_with("i8mm"), "backend was {}", engine_backend());
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        assert_eq!(engine_backend(), "scalar");
    }

    /// Rare characters come out of the model as `<0xNN>` byte pieces. They must reach the caption
    /// as characters (local patch of the vendored crate, see its PATCH.md).
    #[test]
    fn byte_pieces_are_joined_into_characters() {
        // A SentencePiece vocabulary: repeated field 1 = { 1: piece, 2: score, 3: type }.
        let mut proto = Vec::new();
        let mut add = |piece: &str, kind: u8| {
            let mut msg = vec![0x0A, piece.len() as u8];
            msg.extend_from_slice(piece.as_bytes());
            msg.extend_from_slice(&[0x15, 0, 0, 0, 0, 0x18, kind]);
            proto.extend_from_slice(&[0x0A, msg.len() as u8]);
            proto.extend_from_slice(&msg);
        };
        add("\u{2581}a", 1);
        add("b", 1);
        for byte in "蚯蚓".bytes() {
            add(&format!("<0x{byte:02X}>"), 6);
        }
        let vocab = fxtranslate::spm::SpmVocab::from_bytes(&proto);
        assert_eq!(vocab.decode(&[0, 2, 3, 4, 5, 6, 7, 1]), "a蚯蚓b");
        assert_eq!(vocab.decode(&[2, 3, 4]), "蚯");
        // A character cut off half way is dropped; the text around it stays.
        assert_eq!(vocab.decode(&[0, 2, 3, 1]), "ab");
    }

    #[test]
    fn traditional_chinese_source_is_detected_and_simplified_is_not() {
        // A real Traditional sentence and a short Traditional one are refused.
        assert!(looks_traditional("今天的會議現在開始，請各位確認資料與下週的行程。"));
        assert!(looks_traditional("會議開始"));
        // Simplified text stays Simplified, including across a line break.
        assert!(!looks_traditional("今天的会议现在开始"));
        assert!(!looks_traditional("请确认资料与下周的行程。"));
        assert!(!looks_traditional("今天的会议\n现在开始"));
        assert!(!looks_traditional("请确认资料，\n然后开始。"));
        // One Traditional character (a name or a quotation) is not a Traditional caption.
        assert!(!looks_traditional("今天开会讨论了張先生的公司"));
        assert!(!looks_traditional("今天开会讨论了張先生和王先生的公司"));
        assert!(!looks_traditional("我们昨天在会上讨论了「會議」这个词的含义和用法"));
        assert!(!looks_traditional("Hello, 你好 123"));
    }

    #[test]
    fn pair_files_need_the_model_the_shortlist_and_vocabs() {
        let dir = std::env::temp_dir().join(format!("kiku-fx-pair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["model.jaen.intgemm.alphas.bin", "lex.50.50.jaen.s2t.bin", "vocab.jaen.spm"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        assert!(pair_files(&dir, "ja", "en").is_some());
        assert!(pair_files(&dir, "en", "ja").is_none());
        for name in ["model.enzh.intgemm.alphas.bin", "lex.50.50.enzh.s2t.bin", "srcvocab.enzh.spm", "trgvocab.enzh.spm"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let files = pair_files(&dir, "en", "zh").expect("split vocab pair");
        assert_ne!(files.src_vocab, files.trg_vocab);
        assert!(pair_files(&dir, "zh", "en").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
