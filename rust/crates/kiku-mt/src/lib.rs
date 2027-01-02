//! Local M2M100-418M translation: tokenizer, greedy ONNX Runtime decoder, and a worker that
//! never runs on the caption threads.

mod engine;
mod error;
mod firefox;
mod glossary;
mod tokenizer;
mod worker;

pub use engine::{M2m100, TranslateStats, INTRA_THREADS};
pub use error::MtError;
pub use firefox::{engine_backend, FirefoxWorker};
pub use glossary::apply_glossary;
pub use tokenizer::M2mTokenizer;
pub use worker::TranslateWorker;

/// Catalog / settings id of the M2M100 local translation engine (the default).
pub const LOCAL_MODEL_ID: &str = "m2m100-418m";
/// Catalog / settings id of the Firefox (Bergamot) translation models.
pub const FIREFOX_MODEL_ID: &str = "firefox-translations";
