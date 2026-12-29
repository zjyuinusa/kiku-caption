//! A meeting's audio: system loopback and/or microphone, mixed on a monotonic clock and fanned out
//! to independent consumers (speech recognition, recording). A full consumer drops its own chunk
//! (counted, with a rate-limited warning) and never stalls capture or the other consumer. Each
//! consumer has its own queue length ([`Consumer`]): speech gets about a minute, because a stall
//! of the recognizer (a model load, a busy CPU) is caught up afterwards while dropped audio is
//! lost words; the recorder keeps a short queue.
//!
//! A system-audio failure faults every consumer (the meeting's primary source is gone); a
//! microphone failure only silences the microphone.

use crate::capture::{Capture, Source};
use crate::timeline::{MixMetrics, MixTimeline};
use crate::AudioError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub type Chunk = Result<Arc<[i16]>, AudioError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MixOptions {
    pub record_system_audio: bool,
    pub record_microphone: bool,
    pub microphone_device_id: Option<String>,
}

impl MixOptions {
    pub fn any_input(&self) -> bool {
        self.record_system_audio || self.record_microphone
    }
}

/// One consumer of the mix: a name for the logs and its queue length in chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Consumer {
    pub name: &'static str,
    pub capacity: usize,
}

impl Consumer {
    /// Speech recognition: ~60 s of 20 ms chunks (~2 MB at most). A recognizer that stalls for
    /// a while catches up; audio dropped here never reaches it.
    pub const SPEECH: Self = Self { name: "speech", capacity: 3_000 };
    /// The recorder's audio pump drains its queue every 10 ms on its own thread: ~5 s.
    pub const RECORDING: Self = Self { name: "recording", capacity: 256 };
}

/// At most one "dropped" warning per consumer per this long.
const DROP_WARN_EVERY: Duration = Duration::from_secs(10);

struct Branch {
    name: &'static str,
    tx: mpsc::Sender<Chunk>,
    dropped: AtomicU64,
    /// Chunks waiting in the queue after the last send.
    queued: AtomicU64,
    /// Drops not yet reported, and when the last warning was logged.
    warn: Mutex<(u64, Option<Instant>)>,
}

impl Branch {
    fn send(&self, c: &Arc<[i16]>) {
        if self.tx.try_send(Ok(c.clone())).is_err() {
            let total = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
            self.warn_dropped(total, Instant::now());
        }
        self.queued.store((self.tx.max_capacity() - self.tx.capacity()) as u64, Ordering::Relaxed);
    }

    /// Logs a WARN for drops at most every [`DROP_WARN_EVERY`]; returns whether it did.
    fn warn_dropped(&self, total: u64, now: Instant) -> bool {
        let mut w = self.warn.lock().unwrap_or_else(|p| p.into_inner());
        w.0 += 1;
        if w.1.is_some_and(|last| now.duration_since(last) < DROP_WARN_EVERY) {
            return false;
        }
        tracing::warn!(
            consumer = self.name,
            dropped_now = w.0,
            dropped_total = total,
            capacity = self.tx.max_capacity(),
            "audio consumer is not keeping up; mixed audio chunks were dropped"
        );
        *w = (0, Some(now));
        true
    }
}

/// A consumer's counters, for health logging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerHealth {
    pub name: &'static str,
    /// Chunks dropped so far because its queue was full.
    pub dropped: u64,
    /// Chunks waiting in its queue.
    pub queued: u64,
}

pub struct SessionMixer {
    timeline: Arc<MixTimeline>,
    started: Instant,
    stop: Arc<AtomicBool>,
    branches: Arc<Vec<Branch>>,
    system: Arc<Mutex<Option<Capture>>>,
    mic: Arc<Mutex<Option<Capture>>>,
    mix_thread: Option<JoinHandle<()>>,
}

impl SessionMixer {
    /// Starts capture and mixing. Returns one receiver per consumer, in order.
    /// Fails if no input is selected or the system device cannot start; a microphone that cannot
    /// start is skipped with a warning.
    pub fn start(options: &MixOptions, consumers: &[Consumer], frame_ms: u32) -> Result<(Self, Vec<mpsc::Receiver<Chunk>>), AudioError> {
        if !options.any_input() {
            return Err(AudioError::Device("至少需要一个音频输入（系统声音或麦克风）。".into()));
        }
        let timeline = Arc::new(MixTimeline::new(frame_ms, Duration::from_secs(1)));
        let mut receivers = Vec::new();
        let mut branches = Vec::new();
        for consumer in consumers {
            let (tx, rx) = mpsc::channel(consumer.capacity.max(1));
            branches.push(Branch {
                name: consumer.name,
                tx,
                dropped: AtomicU64::new(0),
                queued: AtomicU64::new(0),
                warn: Mutex::new((0, None)),
            });
            receivers.push(rx);
        }
        let system = if options.record_system_audio {
            let t = timeline.clone();
            Some(Capture::start(Source::System, move |pcm| t.append_system(pcm))?)
        } else {
            None
        };
        let mic = if options.record_microphone {
            let t = timeline.clone();
            match Capture::start(Source::Microphone(options.microphone_device_id.clone()), move |pcm| t.append_mic(pcm)) {
                Ok(c) => Some(c),
                Err(e) if system.is_some() => {
                    tracing::warn!(error = %e, "microphone unavailable; continuing with system audio only");
                    None
                }
                Err(e) => return Err(e),
            }
        } else {
            None
        };

        let started = Instant::now();
        let stop = Arc::new(AtomicBool::new(false));
        let branches = Arc::new(branches);
        let system = Arc::new(Mutex::new(system));
        let mic = Arc::new(Mutex::new(mic));
        let mix_thread = {
            let (t, s, b, sys, m) = (timeline.clone(), stop.clone(), branches.clone(), system.clone(), mic.clone());
            std::thread::Builder::new()
                .name("kiku-audio-mix".into())
                .spawn(move || mix_loop(&t, started, &s, &b, &sys, &m, frame_ms))
                .map_err(|e| AudioError::Device(e.to_string()))?
        };
        Ok((Self { timeline, started, stop, branches, system, mic, mix_thread: Some(mix_thread) }, receivers))
    }

    pub fn metrics(&self) -> MixMetrics {
        self.timeline.metrics(self.started.elapsed())
    }

    pub fn dropped_chunks(&self) -> Vec<u64> {
        self.branches.iter().map(|b| b.dropped.load(Ordering::Relaxed)).collect()
    }

    /// Per consumer, in order: dropped and queued chunks.
    pub fn consumers(&self) -> Vec<ConsumerHealth> {
        self.branches
            .iter()
            .map(|b| ConsumerHealth { name: b.name, dropped: b.dropped.load(Ordering::Relaxed), queued: b.queued.load(Ordering::Relaxed) })
            .collect()
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Stops capture, flushes the final partial frame to every consumer and closes them.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        let end = self.started.elapsed();
        if let Some(t) = self.mix_thread.take() {
            let _ = t.join();
        }
        if let Some(c) = self.system.lock().unwrap().take() {
            let _ = c.stop();
        }
        if let Some(c) = self.mic.lock().unwrap().take() {
            let _ = c.stop();
        }
        let tail = self.timeline.flush(end);
        if !tail.is_empty() {
            let tail: Arc<[i16]> = tail.into();
            for b in self.branches.iter() {
                b.send(&tail);
            }
        }
        let m = self.metrics();
        tracing::info!(
            mixed_s = m.mixed_samples as f64 / 16000.0,
            sys_real_s = m.system_real_samples as f64 / 16000.0,
            mic_real_s = m.mic_real_samples as f64 / 16000.0,
            clipped = m.clipped_samples,
            dropped = ?self.dropped_chunks(),
            "audio mixer stopped"
        );
        // Dropping the senders (with `self`) closes the consumers.
    }
}

impl Drop for SessionMixer {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn mix_loop(
    timeline: &MixTimeline,
    started: Instant,
    stop: &AtomicBool,
    branches: &[Branch],
    system: &Mutex<Option<Capture>>,
    mic: &Mutex<Option<Capture>>,
    frame_ms: u32,
) {
    let tick = Duration::from_millis(frame_ms as u64);
    while !stop.load(Ordering::Acquire) {
        let pcm = timeline.produce_up_to(started.elapsed());
        if !pcm.is_empty() {
            let chunk: Arc<[i16]> = pcm.into();
            for b in branches {
                b.send(&chunk);
            }
        }
        // Source health.
        let sys_failed = {
            let mut guard = system.lock().unwrap();
            if guard.as_ref().is_some_and(Capture::is_finished) {
                let res = guard.take().map(Capture::stop);
                Some(res.and_then(Result::err).unwrap_or_else(|| AudioError::Device("系统音频捕获意外结束。".into())))
            } else {
                None
            }
        };
        if let Some(e) = sys_failed {
            tracing::warn!(error = %e, "system audio capture ended unexpectedly; faulting consumers");
            for b in branches {
                let _ = b.tx.try_send(Err(e.clone()));
            }
            return;
        }
        {
            let mut guard = mic.lock().unwrap();
            if guard.as_ref().is_some_and(Capture::is_finished)
                && let Some(Err(e)) = guard.take().map(Capture::stop) {
                    tracing::warn!(error = %e, "microphone ended unexpectedly; continuing without it");
                }
        }
        std::thread::sleep(tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(capacity: usize) -> (Branch, mpsc::Receiver<Chunk>) {
        let (tx, rx) = mpsc::channel(capacity);
        let b = Branch { name: "speech", tx, dropped: AtomicU64::new(0), queued: AtomicU64::new(0), warn: Mutex::new((0, None)) };
        (b, rx)
    }

    #[test]
    fn a_full_consumer_counts_drops_and_warns_at_most_every_ten_seconds() {
        let (b, mut rx) = branch(2);
        let c: Arc<[i16]> = vec![1i16; 320].into();
        for _ in 0..5 {
            b.send(&c);
        }
        assert_eq!(b.dropped.load(Ordering::Relaxed), 3);
        assert_eq!(b.queued.load(Ordering::Relaxed), 2);
        // The first drop warned; the next ones within the window only count.
        let t0 = b.warn.lock().unwrap().1.expect("warned");
        assert_eq!(b.warn.lock().unwrap().0, 2);
        assert!(!b.warn_dropped(4, t0 + Duration::from_secs(9)));
        assert!(b.warn_dropped(5, t0 + Duration::from_secs(11)));
        assert_eq!(b.warn.lock().unwrap().0, 0);
        // Draining makes room again; the queue depth follows the sends.
        while rx.try_recv().is_ok() {}
        b.send(&c);
        assert_eq!((b.dropped.load(Ordering::Relaxed), b.queued.load(Ordering::Relaxed)), (3, 1));
    }

    #[test]
    fn speech_queues_a_minute_and_recording_five_seconds() {
        assert_eq!(Consumer::SPEECH.capacity * 20, 60_000);
        assert_eq!(Consumer::RECORDING.capacity, 256);
    }
}
