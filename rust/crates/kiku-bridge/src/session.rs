//! One extension audio session: PCM frames in, caption events out, finals optionally translated.
//! Captions are not stored anywhere: the session only forwards them to its connection.

use crate::protocol::ServerMessage;
use crate::translate::TranslatorHandle;
use kiku_speech::{CaptionEvent, RunningCaptions};
use std::any::Any;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

/// Translation jobs waiting per session; more and the newest final reports `queue_full`.
const TRANSLATION_QUEUE: usize = 32;
/// How long stop waits for translations already queued.
const TRANSLATION_DRAIN: Duration = Duration::from_secs(10);

pub(crate) type Out = mpsc::Sender<Message>;

pub(crate) fn text(msg: &ServerMessage) -> Message {
    Message::text(msg.to_json())
}

/// Sends without waiting; a full queue drops the message (partials, rate notices).
pub(crate) fn send_lossy(out: &Out, msg: &ServerMessage) {
    let _ = out.try_send(text(msg));
}

/// Sends and waits for room (finals, translations, replies). A closed connection is ignored.
pub(crate) async fn send(out: &Out, msg: &ServerMessage) {
    let _ = out.send(text(msg)).await;
}

/// A final to translate: sequence number, text, its language.
type Job = (u64, String, String);

/// Why a session ended, set by whoever stops it (`stopped`, `meeting_started`, `disconnected`...).
pub(crate) type StopReason = Arc<Mutex<String>>;

pub(crate) struct SessionParams {
    pub running: RunningCaptions,
    pub events: mpsc::UnboundedReceiver<CaptionEvent>,
    pub out: Out,
    pub stop: CancellationToken,
    pub reason: StopReason,
    pub translator: Option<TranslatorHandle>,
    pub target: Option<String>,
    pub lease: Option<Box<dyn Any + Send>>,
}

/// Forwards events until the engine ends or `stop` fires, then stops the engine (bounded flush),
/// forwards what the flush produced, waits briefly for queued translations and sends
/// `audio_stopped`.
pub(crate) async fn run(params: SessionParams) {
    let SessionParams { running, mut events, out, stop, reason, translator, target, lease } = params;
    let (jobs, worker) = match (translator, target) {
        (Some(t), Some(target)) => {
            let (tx, rx) = mpsc::channel::<Job>(TRANSLATION_QUEUE);
            let worker = tokio::spawn(translate_worker(t, target.clone(), rx, out.clone()));
            (Some((tx, target)), Some(worker))
        }
        _ => (None, None),
    };
    let mut forward = Forwarder { out: out.clone(), seq: 0, jobs, faulted: false };
    loop {
        tokio::select! {
            biased;
            ev = events.recv() => match ev {
                Some(ev) => {
                    forward.event(ev).await;
                    if forward.faulted {
                        break;
                    }
                }
                None => break,
            },
            _ = stop.cancelled() => break,
        }
    }
    running.stop().await;
    while let Ok(ev) = events.try_recv() {
        forward.event(ev).await;
    }
    drop(forward.jobs.take());
    if let Some(worker) = worker
        && tokio::time::timeout(TRANSLATION_DRAIN, worker).await.is_err()
    {
        tracing::info!("bridge session: translations still running at stop were abandoned");
    }
    let reason = reason.lock().map(|r| r.clone()).unwrap_or_default();
    let reason = if reason.is_empty() { if forward.faulted { "fault".into() } else { "ended".into() } } else { reason };
    send(&out, &ServerMessage::AudioStopped { reason }).await;
    drop(lease);
}

struct Forwarder {
    out: Out,
    seq: u64,
    jobs: Option<(mpsc::Sender<Job>, String)>,
    faulted: bool,
}

impl Forwarder {
    async fn event(&mut self, ev: CaptionEvent) {
        match ev {
            CaptionEvent::Partial { partial_text, stable_text } => {
                send_lossy(&self.out, &ServerMessage::Partial { text: partial_text, stable: stable_text });
            }
            CaptionEvent::Final { text, start, end, speaker, language, .. } => {
                self.seq += 1;
                let seq = self.seq;
                let translate = self.jobs.as_ref().is_some_and(|(_, target)| {
                    !text.trim().is_empty() && !kiku_core::same_language(&language, target)
                });
                send(
                    &self.out,
                    &ServerMessage::Final { seq, text: text.clone(), start: start.as_secs_f64(), end: end.as_secs_f64(), language: language.clone(), speaker },
                )
                .await;
                if translate && let Some((jobs, _)) = &self.jobs && jobs.try_send((seq, text, language)).is_err() {
                    send(&self.out, &ServerMessage::TranslationFailed { seq, code: "queue_full".into() }).await;
                }
            }
            CaptionEvent::SegmentFailed { start, end, code, .. } => {
                send(&self.out, &ServerMessage::SegmentFailed { start: start.as_secs_f64(), end: end.as_secs_f64(), code }).await;
            }
            CaptionEvent::Faulted { message } => {
                tracing::warn!("bridge session: caption engine faulted");
                send(&self.out, &ServerMessage::error("engine_fault", short(&message))).await;
                self.faulted = true;
            }
            CaptionEvent::State(_) => {}
        }
    }
}

async fn translate_worker(t: TranslatorHandle, target: String, mut rx: mpsc::Receiver<Job>, out: Out) {
    while let Some((seq, text, language)) = rx.recv().await {
        match t.translate_line(&text, &language, &target).await {
            Ok(translated) => send(&out, &ServerMessage::Translation { seq, text: translated }).await,
            Err(e) => send(&out, &ServerMessage::TranslationFailed { seq, code: e.code.as_str().into() }).await,
        }
    }
}

/// Engine fault messages are short diagnostics; keep them bounded.
fn short(s: &str) -> String {
    s.chars().take(200).collect()
}
