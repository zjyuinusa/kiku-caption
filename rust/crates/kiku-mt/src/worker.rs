//! Dedicated translation thread. Caption / audio threads only enqueue; if the queue is full the
//! new request is dropped so captions never wait on the model.

use crate::engine::{M2m100, TranslateStats};
use crate::error::MtError;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

const QUEUE: usize = 4;

struct Job {
    text: String,
    src: String,
    tgt: String,
    reply: mpsc::Sender<Result<TranslateStats, MtError>>,
}

pub struct TranslateWorker {
    tx: SyncSender<Job>,
    dir: PathBuf,
    _thread: JoinHandle<()>,
}

impl TranslateWorker {
    pub fn start(runtime: &Path, model_dir: PathBuf) -> Result<Self, MtError> {
        let dll = if runtime.is_dir() { runtime.join("onnxruntime.dll") } else { runtime.to_path_buf() };
        kiku_ctc::init_onnxruntime(&dll).map_err(|e| MtError::Runtime(e.to_string()))?;
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let dir = model_dir.clone();
        let thread = thread::Builder::new()
            .name("kiku-mt".into())
            .spawn(move || run(rx, model_dir))
            .map_err(|e| MtError::Runtime(e.to_string()))?;
        Ok(Self { tx, dir, _thread: thread })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn translate(&self, text: &str, src: &str, tgt: &str) -> Result<TranslateStats, MtError> {
        self.enqueue(text, src, tgt, false)
    }

    /// Same as [`Self::translate`], but waits for a free queue slot (CLI measurements).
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

fn run(rx: Receiver<Job>, dir: PathBuf) {
    let model: Mutex<Option<Arc<M2m100>>> = Mutex::new(None);
    while let Ok(job) = rx.recv() {
        let result = (|| {
            let mut slot = model.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                *slot = Some(Arc::new(M2m100::load(&dir)?));
            }
            slot.as_ref().unwrap().translate(&job.text, &job.src, &job.tgt)
        })();
        let _ = job.reply.send(result);
    }
}
