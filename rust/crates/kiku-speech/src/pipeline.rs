//! Local realtime captions: Silero VAD segments, one CTC decode per closed segment, and a live
//! partial of the segment that is still open. A streaming model (Japanese: Nemotron) is captioned
//! by [`crate::local_stream`] instead, with the same VAD and events.
//!
//! The previous progressive pipeline re-decoded a growing RMS utterance and kept only the
//! stabilizer's agreed prefix. CTC hypotheses of a lengthening buffer often rewrite the
//! beginning, so that prefix collapsed to a short fragment; finalizing then deleted the whole
//! snapshot, and the rest of the speech was never decoded. VAD segments stay inside the range
//! the CTC export handles (the detector's max speech length) and each one is decoded exactly once
//! for the final.
//!
//! Partials: the detector only yields a segment after it closes, so this pipeline keeps a short
//! ring of recent audio and, while [`VoiceActivityDetector::is_speech`] is true, re-decodes the
//! whole open window from the speech onset (plus a small preroll) in one pass. The first partial
//! of a sentence starts as soon as [`MIN_PARTIAL`] of audio is in; later ones wait for
//! [`LocalVadOptions::partial_interval`] and the time the last decode took (see [`crate::pace`]),
//! and skip when no new audio arrived. A partial that is still running is not queued — the next
//! one decodes the latest audio. A partial whose segment has already closed is dropped. The final
//! text always comes from the closed segment decoded once more in full.

use crate::engines::{i16_to_f32, OfflineTranscriber, SpeechSegment, VadFactory, VoiceActivityDetector};
use crate::local_stream::StreamWorker;
use crate::pace;
use crate::options::SpeechOptionsProvider;
use crate::pause::{PauseCommits, PauseTracker};
use crate::prewarm::SpeechRecognizerPrewarmer;
use crate::speaker::{SpeakerConfig, SpeakerLabeler};
use crate::{SpeechError, SAMPLE_RATE};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinSet};
use tokio_util::sync::CancellationToken;

/// Samples kept so a partial can see the start of the current speech (VAD max is 15 s).
pub(crate) const RING_SECONDS: u64 = 20;
/// Included before the `is_speech` edge. The closed segment, not this window, is the final.
pub(crate) const PREROLL: Duration = Duration::from_millis(500);
/// Shorter open windows are not worth a partial decode.
const MIN_PARTIAL: Duration = Duration::from_millis(200);
/// Longest the next sentence's live text waits for the finals before it. Finals that take longer
/// have a backlog, and live text late in order is better than none.
const MAX_FINAL_HOLD: Duration = Duration::from_secs(2);
/// Latency samples kept per list, so a long meeting cannot grow the metrics without bound.
const LATENCY_SAMPLES: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionPipelineState {
    Idle,
    Starting,
    Running,
    Stopped,
    Faulted,
}

/// Why a caption was closed. Local mode uses `Silence` for a VAD segment and `FlushRequested`
/// for the segment still open at stop. The other variants remain so older callers keep compiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum FinalizeReason {
    None,
    Silence,
    PunctuationStable,
    MaxSentenceLength,
    MaxWait,
    FlushRequested,
}

/// Events for the UI. Caption text never reaches the logs; only counts and codes do.
#[derive(Debug, Clone, PartialEq)]
pub enum CaptionEvent {
    State(CaptionPipelineState),
    /// Local mode: `partial_text` is the latest hypothesis of the open segment and `stable_text`
    /// is empty. Segmented API mode: both empty, meaning "someone is speaking / a segment is being
    /// transcribed" (an activity indicator, no text). Streaming API mode: `stable_text` is the
    /// confirmed text not yet emitted as a final and `partial_text` the provisional tail (both
    /// empty when speech starts).
    Partial { partial_text: String, stable_text: String },
    /// A finished caption. `speaker` is "S1", "S2", ... when speaker labels are enabled.
    /// `language` is `ja` in local mode, and the detected language (`ja`/`zh`/`en`/`ko`/`und`) in API mode.
    Final { text: String, start: Duration, end: Duration, reason: FinalizeReason, speaker: Option<String>, language: String },
    /// One segment could not be transcribed and was dropped; captioning continues. Emitted in
    /// segment order.
    SegmentFailed { start: Duration, end: Duration, code: String, message: String },
    Faulted { message: String },
}

/// Performance and back-pressure metrics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaptionMetrics {
    pub partial_count: u64,
    pub final_count: u64,
    pub rtf: f64,
    pub last_inference_ms: u64,
    pub partial_latency_ms: u64,
    pub final_latency_ms: u64,
    /// Wall time spent in partial decodes.
    pub partial_decode_ms: u64,
    /// Wall time spent in final decodes.
    pub final_decode_ms: u64,
    /// Wall time spent in the voice-activity detector.
    pub vad_ms: u64,
    /// Wall time spent labelling speakers.
    pub speaker_ms: u64,
    /// Wall time from the first speech of a sentence to its first visible partial, one entry per
    /// sentence. Measured where the sentence is known, so a partial of the previous sentence is
    /// never counted against this one.
    pub first_partial_latencies_ms: Vec<u64>,
    /// Wall time between two visible partials of one sentence, one entry per refresh.
    pub partial_gaps_ms: Vec<u64>,
    /// Sum of [`Self::final_latency_ms`] over every emitted final (mean = sum / `final_count`).
    pub final_latency_total_ms: u64,
    pub queue_depth_ms: u64,
    /// Partials skipped because the previous partial decode was still running.
    pub skipped_cycles: u64,
    pub audio_received_seconds: f64,
    pub audio_finalized_seconds: f64,
    pub audio_discarded_seconds: f64,
    pub pending_audio_seconds: f64,
    pub empty_candidate_count: u64,
    /// Segments dropped after a failed decode or request.
    pub failed_segment_count: u64,
    /// Streaming API mode: audio sent to the server (billed per second), replays included.
    pub streamed_audio_seconds: f64,
    /// Streaming API mode: connections opened (1 + reconnects and rotations).
    pub connection_count: u64,
    /// Streaming API mode: time to open the last connection (connect + session setup).
    pub last_connect_ms: u64,
    /// Local streaming: the longest time the audio loop spent on one event instead of taking
    /// audio (a stall longer than the audio queue drops audio).
    pub max_audio_stall_ms: u64,
    /// Local streaming: the slowest speaker labelling of one utterance (runs off the audio loop).
    pub slowest_label_ms: u64,
}

/// How often to re-decode the open segment, and how long stop waits for a final already running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalVadOptions {
    pub partial_interval: Duration,
    pub stop_timeout: Duration,
}

impl Default for LocalVadOptions {
    fn default() -> Self {
        Self { partial_interval: Duration::from_secs(1), stop_timeout: Duration::from_secs(60) }
    }
}

#[derive(Clone)]
enum ModelSource {
    Ready(Arc<dyn OfflineTranscriber>),
    Prewarmed { prewarmer: Arc<SpeechRecognizerPrewarmer>, provider: SpeechOptionsProvider },
}

/// Builds one local-mode meeting. Cheap to clone; each [`LocalVadPipeline::start`] is one session.
#[derive(Clone)]
pub struct LocalVadPipeline {
    source: ModelSource,
    vad: VadFactory,
    speakers: Option<SpeakerConfig>,
    options: LocalVadOptions,
    pauses: Option<PauseCommits>,
}

impl LocalVadPipeline {
    /// A pipeline over an already loaded CTC model.
    pub fn new(transcriber: Arc<dyn OfflineTranscriber>, vad: VadFactory) -> Self {
        Self { source: ModelSource::Ready(transcriber), vad, speakers: None, options: LocalVadOptions::default(), pauses: None }
    }

    /// Loads the model from the prewarmer (or its loader) when the session starts.
    pub fn from_prewarmer(prewarmer: Arc<SpeechRecognizerPrewarmer>, vad: VadFactory, provider: SpeechOptionsProvider) -> Self {
        Self {
            source: ModelSource::Prewarmed { prewarmer, provider },
            vad,
            speakers: None,
            options: LocalVadOptions::default(),
            pauses: None,
        }
    }

    /// Labels every final with a speaker ("S1", ...). Without it `speaker` is always `None`.
    pub fn with_speakers(mut self, speakers: SpeakerConfig) -> Self {
        self.speakers = Some(speakers);
        self
    }

    pub fn with_options(mut self, options: LocalVadOptions) -> Self {
        self.options = options;
        self
    }

    /// A streaming model commits its text at pauses in long speech ([`crate::pause`]). Segment
    /// models ignore it.
    pub fn with_pauses(mut self, pauses: PauseCommits) -> Self {
        self.pauses = Some(pauses);
        self
    }

    /// Creates the VAD and resolves the model, then captions `audio` (16 kHz mono i16 chunks).
    /// A VAD or model failure is returned here; nothing is spawned.
    pub async fn start<E>(
        &self,
        audio: mpsc::Receiver<Result<Arc<[i16]>, E>>,
        language: &str,
        events: mpsc::UnboundedSender<CaptionEvent>,
    ) -> Result<CaptionSession, SpeechError>
    where
        E: std::fmt::Display + Send + 'static,
    {
        let _ = events.send(CaptionEvent::State(CaptionPipelineState::Starting));
        let vad = match create_vad(self.vad.clone()).await {
            Ok(vad) => vad,
            Err(e) => {
                let _ = events.send(CaptionEvent::State(CaptionPipelineState::Faulted));
                return Err(e);
            }
        };
        let model = match self.resolve_model(language).await {
            Ok(model) => model,
            Err(e) => {
                let _ = events.send(CaptionEvent::State(CaptionPipelineState::Faulted));
                return Err(e);
            }
        };
        let shared = Arc::new(LocalShared::default());
        let cancel = CancellationToken::new();
        let ring = (RING_SECONDS * u64::from(SAMPLE_RATE)) as usize;
        if model.is_streaming() {
            let pauses = match &self.pauses {
                Some(p) => match create_vad(p.detector.clone()).await {
                    Ok(detector) => Some(PauseTracker::new(detector, p.options, p.enabled.clone())),
                    Err(e) => {
                        let _ = events.send(CaptionEvent::State(CaptionPipelineState::Faulted));
                        return Err(e);
                    }
                },
                None => None,
            };
            let worker = StreamWorker::new(
                model,
                vad,
                self.speakers.as_ref().map(SpeakerLabeler::new),
                events,
                cancel.clone(),
                shared.clone(),
                self.options.stop_timeout,
                kiku_core::language_tag(language),
                ring,
                pauses,
            );
            let task = tokio::spawn(worker.run(audio));
            return Ok(CaptionSession { cancel, task, shared });
        }
        let worker = LocalWorker {
            model,
            vad,
            speakers: self.speakers.as_ref().map(|c| Arc::new(tokio::sync::Mutex::new(SpeakerLabeler::new(c)))),
            events,
            cancel: cancel.clone(),
            shared: shared.clone(),
            log: AudioLog::new(ring),
            fed: 0,
            open_start: None,
            partial_gen: 0,
            partial_dirty: false,
            partials: JoinSet::new(),
            partial_rest: None,
            final_hold: None,
            last_partial_fed: 0,
            last_partial_done: None,
            last_partial_decode: Duration::ZERO,
            sentence_opened_at: None,
            first_partial_pending: false,
            last_partial_emitted_at: None,
            queue: VecDeque::new(),
            finals: JoinSet::new(),
            flushing: false,
            last_final_end: Duration::ZERO,
            // A zero period makes `Interval` panic. User settings clamp this further (200 ms–5 s).
            partial_interval: self.options.partial_interval.max(Duration::from_millis(1)),
            stop_timeout: self.options.stop_timeout,
            language: kiku_core::language_tag(language),
        };
        let task = tokio::spawn(worker.run(audio));
        Ok(CaptionSession { cancel, task, shared })
    }

    /// Resolves the model now (loading it can take many seconds on a slow CPU), so that
    /// [`Self::start`] begins taking audio at once. Call it before audio capture starts.
    pub async fn prepared(self, language: &str) -> Result<Self, SpeechError> {
        if matches!(self.source, ModelSource::Ready(_)) {
            return Ok(self);
        }
        let model = self.resolve_model(language).await?;
        Ok(Self { source: ModelSource::Ready(model), ..self })
    }

    async fn resolve_model(&self, language: &str) -> Result<Arc<dyn OfflineTranscriber>, SpeechError> {
        match &self.source {
            ModelSource::Ready(model) => Ok(model.clone()),
            ModelSource::Prewarmed { prewarmer, provider } => {
                let options = provider.for_language(language);
                // The terms are snapshotted per session, around the shared warm model.
                prewarmer.acquire(&options).await
            }
        }
    }
}

async fn create_vad(factory: VadFactory) -> Result<Box<dyn VoiceActivityDetector>, SpeechError> {
    match tokio::task::spawn_blocking(move || factory()).await {
        Ok(result) => result,
        Err(e) => Err(SpeechError::new("internal", format!("VAD creation failed: {e}"))),
    }
}

/// A running local session. Dropping it without [`CaptionSession::stop`] leaves the task running
/// until the audio source ends.
pub struct CaptionSession {
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
    shared: Arc<LocalShared>,
}

impl CaptionSession {
    pub fn metrics(&self) -> CaptionMetrics {
        let a = lock(&self.shared.audio);
        let mut m = lock(&self.shared.metrics).clone();
        let secs = |n: u64| n as f64 / f64::from(SAMPLE_RATE);
        m.audio_received_seconds = secs(a.received);
        m.audio_finalized_seconds = secs(a.finalized);
        m.audio_discarded_seconds = secs(a.discarded);
        m.pending_audio_seconds = secs(a.outstanding);
        m.queue_depth_ms = a.outstanding * 1000 / u64::from(SAMPLE_RATE);
        m.slowest_label_ms = self.shared.label_ms.load(std::sync::atomic::Ordering::Relaxed);
        m
    }

    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// Requests a stop, then waits for the VAD flush and (bounded) final decodes.
    pub async fn stop(self) {
        self.cancel.cancel();
        let _ = self.task.await;
    }
}

#[derive(Default)]
pub(crate) struct AudioCounters {
    pub received: u64,
    pub finalized: u64,
    pub discarded: u64,
    pub outstanding: u64,
}

#[derive(Default)]
pub(crate) struct LocalShared {
    pub metrics: Mutex<CaptionMetrics>,
    /// The slowest speaker labelling, in ms (written by the labelling task).
    pub label_ms: Arc<std::sync::atomic::AtomicU64>,
    pub audio: Mutex<AudioCounters>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn samples_of(duration: Duration) -> u64 {
    (duration.as_secs_f64() * f64::from(SAMPLE_RATE)).round() as u64
}

/// Recent PCM addressed by absolute sample index (the same clock as the VAD). A full ring drops
/// the oldest samples in O(dropped) instead of shifting the whole buffer on every audio chunk.
pub(crate) struct AudioLog {
    origin: u64,
    samples: VecDeque<i16>,
    capacity: usize,
}

impl AudioLog {
    pub(crate) fn new(capacity: usize) -> Self {
        Self { origin: 0, samples: VecDeque::new(), capacity }
    }

    pub(crate) fn push(&mut self, chunk: &[i16]) {
        self.samples.extend(chunk.iter().copied());
        let overflow = self.samples.len().saturating_sub(self.capacity);
        if overflow > 0 {
            self.samples.drain(..overflow);
            self.origin += overflow as u64;
        }
    }

    pub(crate) fn slice(&self, start: u64, end: u64) -> Vec<i16> {
        let start = start.max(self.origin);
        let end = end.min(self.origin + self.samples.len() as u64);
        if end <= start {
            return Vec::new();
        }
        let a = (start - self.origin) as usize;
        let b = (end - self.origin) as usize;
        let (first, second) = self.samples.as_slices();
        let mut out = Vec::with_capacity(b - a);
        if b <= first.len() {
            out.extend_from_slice(&first[a..b]);
        } else if a >= first.len() {
            out.extend_from_slice(&second[a - first.len()..b - first.len()]);
        } else {
            out.extend_from_slice(&first[a..]);
            out.extend_from_slice(&second[..b - first.len()]);
        }
        out
    }
}

struct FinalJob {
    start: Duration,
    end: Duration,
    flushed: bool,
    samples: Arc<[f32]>,
    queued_at: Instant,
}

struct FinalDone {
    start: Duration,
    end: Duration,
    speaker: Option<String>,
    flushed: bool,
    samples: u64,
    queued_at: Instant,
    elapsed: Duration,
    speaker_elapsed: Duration,
    result: Result<String, SpeechError>,
}

type PartialDone = (u64, Duration, Result<String, SpeechError>);

struct LocalWorker {
    model: Arc<dyn OfflineTranscriber>,
    vad: Box<dyn VoiceActivityDetector>,
    /// Labels each final inside its job (finals run one at a time, in order), never on the
    /// audio loop.
    speakers: Option<Arc<tokio::sync::Mutex<SpeakerLabeler>>>,
    events: mpsc::UnboundedSender<CaptionEvent>,
    cancel: CancellationToken,
    shared: Arc<LocalShared>,
    log: AudioLog,
    fed: u64,
    /// Absolute index where the open speech is taken to start. `None` while not in speech.
    open_start: Option<u64>,
    /// Bumped when the open segment closes, so an in-flight partial of it is discarded.
    partial_gen: u64,
    /// A tick arrived while a partial was running; decode the latest audio when it finishes.
    partial_dirty: bool,
    partials: JoinSet<PartialDone>,
    /// No partial before this, for a model that paces them.
    partial_rest: Option<Instant>,
    /// Since when live text has been held back for a final ([`MAX_FINAL_HOLD`]).
    final_hold: Option<Instant>,
    /// Audio clock (`fed`) at the start of the last partial decode; no new audio, no partial.
    last_partial_fed: u64,
    /// When the last partial decode finished, and how long it took (both drive the pacing).
    last_partial_done: Option<Instant>,
    last_partial_decode: Duration,
    /// When the audio that opened the current sentence arrived.
    sentence_opened_at: Option<Instant>,
    /// No visible partial of the current sentence yet.
    first_partial_pending: bool,
    /// When the last visible partial of the current sentence was emitted.
    last_partial_emitted_at: Option<Instant>,
    queue: VecDeque<FinalJob>,
    finals: JoinSet<FinalDone>,
    flushing: bool,
    last_final_end: Duration,
    partial_interval: Duration,
    stop_timeout: Duration,
    /// The session's recognition language, stored on every final.
    language: String,
}

impl LocalWorker {
    async fn run<E: std::fmt::Display>(mut self, mut audio: mpsc::Receiver<Result<Arc<[i16]>, E>>) {
        self.emit(CaptionEvent::State(CaptionPipelineState::Running));
        let mut faulted = false;
        // The tick lets a partial retry (an empty first one, or a dirty audio window) start
        // after its pacing delay even when no new audio chunk arrives; with fresh audio every
        // chunk already calls `kick_partial`, which is cheap.
        let tick_every = self.partial_interval.min(Duration::from_millis(200)).max(Duration::from_millis(20));
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + tick_every, tick_every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                Some(joined) = self.finals.join_next(), if !self.finals.is_empty() => self.on_final(joined),
                Some(joined) = self.partials.join_next(), if !self.partials.is_empty() => self.on_partial(joined),
                _ = tick.tick() => self.kick_partial(),
                item = audio.recv() => match item {
                    None => break,
                    Some(Ok(samples)) => self.feed(&samples),
                    Some(Err(e)) => {
                        self.fault(e.to_string());
                        faulted = true;
                        break;
                    }
                },
                _ = self.cancel.cancelled() => {
                    while let Ok(item) = audio.try_recv() {
                        match item {
                            Ok(samples) => self.feed(&samples),
                            Err(e) => {
                                self.fault(e.to_string());
                                faulted = true;
                                break;
                            }
                        }
                    }
                    break;
                }
            }
        }
        drop(audio);
        self.finish(faulted).await;
    }

    fn fault(&self, message: String) {
        tracing::error!(%message, "local caption pipeline faulted");
        self.emit(CaptionEvent::Faulted { message });
        self.cancel.cancel();
    }

    fn feed(&mut self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        let chunk_start = self.fed;
        lock(&self.shared.audio).received += samples.len() as u64;
        self.log.push(samples);
        self.fed += samples.len() as u64;
        let vad_started = Instant::now();
        self.vad.accept(&i16_to_f32(samples));
        lock(&self.shared.metrics).vad_ms += vad_started.elapsed().as_millis() as u64;
        self.take_segments(chunk_start);
        self.kick_partial();
    }

    /// Pops every segment the detector has closed and updates the open-speech window.
    fn take_segments(&mut self, chunk_start: u64) {
        let mut last_end = None;
        while let Some(segment) = self.vad.pop() {
            last_end = Some(samples_of(segment.end()));
            self.enqueue(segment);
        }
        if last_end.is_some() {
            self.partial_gen = self.partial_gen.wrapping_add(1);
            self.last_partial_done = None;
            self.last_partial_decode = Duration::ZERO;
        }
        if self.vad.is_speech() {
            if let Some(end) = last_end {
                // A max-length cut: the next partial starts where the closed segment ended.
                self.open_sentence(end);
            } else if self.open_start.is_none() {
                self.open_sentence(chunk_start.saturating_sub(samples_of(PREROLL)));
            }
        } else {
            // Speech that never became a segment (shorter than the VAD minimum) drops its partial.
            if self.open_start.take().is_some() && last_end.is_none() {
                self.partial_gen = self.partial_gen.wrapping_add(1);
            }
            self.open_start = None;
            self.last_partial_done = None;
            self.last_partial_decode = Duration::ZERO;
            self.sentence_opened_at = None;
            self.first_partial_pending = false;
            self.last_partial_emitted_at = None;
        }
    }

    /// Opens (or reopens) the live window of a sentence. Its first visible partial is timed from
    /// here, where the sentence is known, instead of being matched to a final afterwards.
    fn open_sentence(&mut self, start: u64) {
        self.open_start = Some(start);
        // A new sentence starts its pacing fresh: its first partial is not held back by the
        // decode time of the previous one.
        self.last_partial_done = None;
        self.last_partial_decode = Duration::ZERO;
        self.sentence_opened_at = Some(Instant::now());
        self.first_partial_pending = true;
        self.last_partial_emitted_at = None;
    }

    fn enqueue(&mut self, segment: SpeechSegment) {
        if segment.samples.is_empty() {
            return;
        }
        let (start, end) = (segment.start, segment.end());
        let samples: Arc<[f32]> = segment.samples.into();
        lock(&self.shared.audio).outstanding += samples.len() as u64;
        self.queue.push_back(FinalJob {
            start,
            end,
            flushed: self.flushing,
            samples,
            queued_at: Instant::now(),
        });
        self.launch_final();
    }

    fn launch_final(&mut self) {
        if !self.finals.is_empty() {
            return;
        }
        let Some(job) = self.queue.pop_front() else { return };
        let model = self.model.clone();
        let n = job.samples.len() as u64;
        let speakers = self.speakers.clone();
        let label_ms = self.shared.label_ms.clone();
        self.finals.spawn(async move {
            let started = Instant::now();
            let samples = job.samples.clone();
            // The final always decodes the closed segment: a live partial covers a window that
            // includes preroll and may add words the segment does not, so it is never reused.
            let decode = async move {
                let result = match tokio::task::spawn_blocking(move || model.transcribe(&samples)).await {
                    Ok(result) => result,
                    Err(e) => Err(SpeechError::new("internal", format!("local recognition task failed: {e}"))),
                };
                (result, started.elapsed())
            };
            // The label is computed beside the decode; jobs run one at a time, so labels are
            // still assigned in order.
            let label = async {
                let Some(labeler) = speakers else {
                    return (None, Duration::ZERO);
                };
                let t = Instant::now();
                let label = labeler.lock().await.label_samples(job.samples.clone()).await;
                let spent = t.elapsed();
                label_ms.fetch_max(spent.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
                (label, spent)
            };
            let ((result, elapsed), (speaker, speaker_elapsed)) = tokio::join!(decode, label);
            FinalDone {
                start: job.start,
                end: job.end,
                speaker,
                flushed: job.flushed,
                samples: n,
                queued_at: job.queued_at,
                elapsed,
                speaker_elapsed,
                result,
            }
        });
    }

    fn on_final(&mut self, joined: Result<FinalDone, JoinError>) {
        if let Ok(done) = joined {
            self.emit_final(done);
        }
        self.launch_final();
        if self.finals.is_empty() {
            // Caught up. Reset here and not only in `kick_partial`, which does not run between
            // sentences: a later hold would otherwise count from this one.
            self.final_hold = None;
        }
    }

    fn emit_final(&mut self, done: FinalDone) {
        {
            let mut a = lock(&self.shared.audio);
            a.outstanding = a.outstanding.saturating_sub(done.samples);
            a.finalized += done.samples;
        }
        let audio_seconds = done.samples as f64 / f64::from(SAMPLE_RATE);
        let mut m = lock(&self.shared.metrics);
        match done.result {
            Ok(text) => {
                let elapsed_ms = done.elapsed.as_millis() as u64;
                m.last_inference_ms = elapsed_ms;
                m.final_decode_ms += elapsed_ms;
                m.speaker_ms += done.speaker_elapsed.as_millis() as u64;
                m.rtf = if audio_seconds > 0.0 { done.elapsed.as_secs_f64() / audio_seconds } else { 0.0 };
                let text = text.trim();
                if text.is_empty() {
                    m.empty_candidate_count += 1;
                    return;
                }
                let latency_ms = done.queued_at.elapsed().as_millis() as u64;
                m.final_count += 1;
                m.final_latency_ms = latency_ms;
                m.final_latency_total_ms += latency_ms;
                drop(m);
                let start = done.start.max(self.last_final_end);
                let end = done.end.max(start);
                self.last_final_end = end;
                let reason = if done.flushed { FinalizeReason::FlushRequested } else { FinalizeReason::Silence };
                self.emit(CaptionEvent::Final { text: text.to_string(), start, end, reason, speaker: done.speaker, language: self.language.clone() });
            }
            Err(e) => {
                m.failed_segment_count += 1;
                m.speaker_ms += done.speaker_elapsed.as_millis() as u64;
                drop(m);
                tracing::warn!(code = %e.code, "local segment transcription failed; segment dropped");
                self.emit(CaptionEvent::SegmentFailed { start: done.start, end: done.end, code: e.code, message: e.message });
            }
        }
    }

    /// Decodes the open speech unless a partial is already running (then the latest audio wins
    /// on the next completion). Called for every audio chunk and on a tick, so everything before
    /// the copy of the window is plain arithmetic and no decode starts below MIN_PARTIAL.
    fn kick_partial(&mut self) {
        let Some(open_start) = self.open_start else { return };
        if !self.partials.is_empty() {
            self.partial_dirty = true;
            lock(&self.shared.metrics).skipped_cycles += 1;
            return;
        }
        if self.model.paces_partials()
            && (!self.finals.is_empty() || !self.queue.is_empty() || self.partial_rest.is_some_and(|t| Instant::now() < t))
        {
            lock(&self.shared.metrics).skipped_cycles += 1;
            return;
        }
        // The next sentence's live text replaces the line of the one before, so it waits for that
        // final: shown earlier, the finished sentence would vanish and then come back.
        if self.model.steady_partials() && (!self.finals.is_empty() || !self.queue.is_empty()) {
            if self.final_hold.get_or_insert_with(Instant::now).elapsed() < MAX_FINAL_HOLD {
                lock(&self.shared.metrics).skipped_cycles += 1;
                return;
            }
        }
        let end = self.fed;
        let start = open_start.max(end.saturating_sub(samples_of(Duration::from_secs(RING_SECONDS))));
        let min_partial = samples_of(MIN_PARTIAL);
        // A partial is one decode of the whole open window (the same audio the final sees, plus
        // the small preroll), never a spliced tail: a second decoder's punctuation and word
        // choices at the joint would repeat or drop words.
        if end.saturating_sub(start) < min_partial {
            return;
        }
        // The first partial of a sentence is not delayed; an empty one is retried after
        // FIRST_RETRY; later ones wait for the configured interval and the last decode time.
        let first = self.first_partial_pending;
        let new_audio = self.fed > self.last_partial_fed;
        let since = self.last_partial_done.map(|t| t.elapsed());
        let interval = self.partial_interval.max(self.model.min_partial_interval());
        let sentence = Duration::from_secs_f64(end.saturating_sub(open_start) as f64 / f64::from(SAMPLE_RATE));
        let wait = if self.model.steady_partials() {
            pace::steady_wait(interval, self.last_partial_decode)
        } else {
            pace::partial_wait(interval, self.last_partial_decode, sentence)
        };
        if !pace::should_start_partial(first, new_audio, false, since, wait) {
            return;
        }
        let pcm = self.log.slice(start, end);
        if pcm.len() < min_partial as usize {
            return;
        }
        let generation = self.partial_gen;
        let model = self.model.clone();
        let started = Instant::now();
        self.last_partial_fed = self.fed;
        self.partials.spawn(async move {
            let samples = i16_to_f32(&pcm);
            let result = match tokio::task::spawn_blocking(move || model.transcribe_partial(&samples)).await {
                Ok(result) => result,
                Err(e) => Err(SpeechError::new("internal", format!("partial recognition task failed: {e}"))),
            };
            (generation, started.elapsed(), result)
        });
    }

    fn on_partial(&mut self, joined: Result<PartialDone, JoinError>) {
        let Ok((generation, elapsed, result)) = joined else { return };
        let current = generation == self.partial_gen;
        if current {
            // A late result of a closed segment must not pace the next sentence.
            self.last_partial_done = Some(Instant::now());
            self.last_partial_decode = elapsed;
        }
        lock(&self.shared.metrics).partial_decode_ms += elapsed.as_millis() as u64;
        if self.model.paces_partials() {
            // As long a rest as the decode took, so a final rarely queues behind a partial.
            self.partial_rest = Some(Instant::now() + elapsed);
            self.partial_dirty = false;
        }
        if generation == self.partial_gen
            && self.open_start.is_some()
            && let Ok(text) = result
        {
            let text = text.trim();
            if !text.is_empty() {
                let now = Instant::now();
                {
                    let mut m = lock(&self.shared.metrics);
                    m.partial_count += 1;
                    m.partial_latency_ms = elapsed.as_millis() as u64;
                    if self.first_partial_pending {
                        if let Some(opened) = self.sentence_opened_at
                            && m.first_partial_latencies_ms.len() < LATENCY_SAMPLES
                        {
                            m.first_partial_latencies_ms.push(now.duration_since(opened).as_millis() as u64);
                        }
                    } else if let Some(last) = self.last_partial_emitted_at
                        && m.partial_gaps_ms.len() < LATENCY_SAMPLES
                    {
                        m.partial_gaps_ms.push(now.duration_since(last).as_millis() as u64);
                    }
                }
                self.first_partial_pending = false;
                self.last_partial_emitted_at = Some(now);
                self.emit(CaptionEvent::Partial { partial_text: text.to_string(), stable_text: String::new() });
            }
        } else if generation == self.partial_gen
            && let Err(e) = result
        {
            tracing::warn!(code = %e.code, "local partial transcription failed");
        }
        if self.partial_dirty {
            self.partial_dirty = false;
            self.kick_partial();
        }
    }

    async fn finish(&mut self, faulted: bool) {
        self.vad.flush();
        self.flushing = true;
        self.take_segments(self.fed);
        self.open_start = None;
        self.partial_gen = self.partial_gen.wrapping_add(1);
        self.partials.abort_all();
        while self.partials.join_next().await.is_some() {}
        self.wait_finals().await;
        self.emit(CaptionEvent::State(if faulted {
            CaptionPipelineState::Faulted
        } else {
            CaptionPipelineState::Stopped
        }));
    }

    async fn wait_finals(&mut self) {
        let cancel = self.cancel.clone();
        let timeout = self.stop_timeout;
        let deadline = async move {
            cancel.cancelled().await;
            tokio::time::sleep(timeout).await;
        };
        tokio::pin!(deadline);
        self.launch_final();
        loop {
            if self.finals.is_empty() && self.queue.is_empty() {
                break;
            }
            tokio::select! {
                biased;
                Some(joined) = self.finals.join_next(), if !self.finals.is_empty() => self.on_final(joined),
                _ = &mut deadline => break,
            }
        }
        let abandoned = self.finals.len() + self.queue.len();
        if abandoned == 0 {
            return;
        }
        tracing::warn!(abandoned, "stop timed out; outstanding local segments were abandoned");
        self.finals.abort_all();
        while self.finals.join_next().await.is_some() {}
        let mut a = lock(&self.shared.audio);
        let lost: u64 = self.queue.drain(..).map(|j| j.samples.len() as u64).sum();
        // The in-flight final's samples were already moved into the task. Count them as discarded
        // by zeroing whatever is still outstanding after the queued jobs.
        let inflight = a.outstanding.saturating_sub(lost);
        a.outstanding = 0;
        a.discarded += lost + inflight;
    }

    fn emit(&self, event: CaptionEvent) {
        let _ = self.events.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::ThresholdVad;
    use crate::local::TranscriberLoader;
    use crate::options::SpeechOptions;
    use crate::speaker::tests::SignEmbedder;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct Len;
    impl OfflineTranscriber for Len {
        fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
            Ok(samples.len().to_string())
        }
    }

    /// Records the length of every decode, so a test can check what each partial decodes.
    struct Recorded(Mutex<Vec<usize>>);
    impl OfflineTranscriber for Recorded {
        fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
            self.0.lock().unwrap().push(samples.len());
            Ok(samples.len().to_string())
        }
    }

    /// Each decode takes `delay`, like a slow CPU.
    struct Slow(Duration);
    impl OfflineTranscriber for Slow {
        fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
            std::thread::sleep(self.0);
            Ok(samples.len().to_string())
        }
    }

    /// Later partials wait 1.5 s; the first of each sentence must not.
    struct Floor;
    impl OfflineTranscriber for Floor {
        fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
            Ok(samples.len().to_string())
        }
        fn min_partial_interval(&self) -> Duration {
            Duration::from_millis(1500)
        }
    }

    /// Text is the first sample converted back to i16 (ThresholdVad keeps the raw value as f32).
    struct First;
    impl OfflineTranscriber for First {
        fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
            let v = samples.first().copied().unwrap_or(0.0);
            Ok(format!("{}", (v * 32768.0).round() as i16))
        }
    }

    struct Fixed(&'static str);
    impl OfflineTranscriber for Fixed {
        fn transcribe(&self, _: &[f32]) -> Result<String, SpeechError> {
            Ok(self.0.into())
        }
    }

    struct Boom;
    impl OfflineTranscriber for Boom {
        fn transcribe(&self, _: &[f32]) -> Result<String, SpeechError> {
            Err(SpeechError::new("decode_failed", "ctc"))
        }
    }

    /// The first call blocks until `hold` is cleared and signals `entered`. Later calls return.
    struct HoldFirst {
        hold: Arc<AtomicBool>,
        entered: tokio::sync::mpsc::Sender<()>,
        calls: Arc<AtomicUsize>,
    }

    impl OfflineTranscriber for HoldFirst {
        fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
            let n = samples.len();
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = self.entered.blocking_send(());
                while self.hold.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            Ok(n.to_string())
        }
    }

    fn pipeline(model: Arc<dyn OfflineTranscriber>, options: LocalVadOptions) -> LocalVadPipeline {
        LocalVadPipeline::new(model, ThresholdVad::factory()).with_options(options)
    }

    fn speech(value: i16, n: usize) -> Arc<[i16]> {
        vec![value; n].into()
    }

    fn silence(n: usize) -> Arc<[i16]> {
        vec![0; n].into()
    }

    async fn collect(mut rx: mpsc::UnboundedReceiver<CaptionEvent>) -> Vec<CaptionEvent> {
        let mut out = Vec::new();
        while let Some(e) = rx.recv().await {
            out.push(e);
        }
        out
    }

    fn finals(events: &[CaptionEvent]) -> Vec<(String, FinalizeReason, Option<String>)> {
        events
            .iter()
            .filter_map(|e| match e {
                CaptionEvent::Final { text, reason, speaker, .. } => Some((text.clone(), *reason, speaker.clone())),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_closed_segment_is_one_final_and_the_open_window_is_not() {
        // 0.5 s of silence, then 1 s of speech, then silence. The partial preroll reaches back
        // into the silence, so a partial is longer than the VAD segment. The final must be the
        // segment (16000 samples), not that window.
        let p = pipeline(Arc::new(Len), LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(8);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(silence(8_000))).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        let partial = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match ev_rx.recv().await {
                    Some(CaptionEvent::Partial { partial_text, stable_text }) => return (partial_text, stable_text),
                    Some(_) => {}
                    None => panic!("events ended before a partial"),
                }
            }
        })
        .await
        .expect("partial of the open segment");
        assert_eq!(partial, ("24000".into(), String::new()));
        tx.send(Ok(silence(1_600))).await.unwrap();
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session.stop().await;
        let events = collect(ev_rx).await;
        assert_eq!(finals(&events), vec![("16000".into(), FinalizeReason::Silence, None)]);
        assert!(matches!(events.last(), Some(CaptionEvent::State(CaptionPipelineState::Stopped))));
    }

    #[tokio::test]
    async fn finals_carry_the_session_language() {
        let p = pipeline(Arc::new(Fixed("hello")), LocalVadOptions::default());
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "en-US", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        tx.send(Ok(silence(1_600))).await.unwrap();
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session.stop().await;
        let languages: Vec<String> = collect(ev_rx)
            .await
            .into_iter()
            .filter_map(|e| match e {
                CaptionEvent::Final { language, .. } => Some(language),
                _ => None,
            })
            .collect();
        assert_eq!(languages, vec!["en".to_string()]);
    }

    #[tokio::test]
    async fn partials_are_emitted_once_per_interval_while_speech_stays_open() {
        let interval = Duration::from_millis(80);
        let p = pipeline(Arc::new(Len), LocalVadOptions { partial_interval: interval, ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        let mut times = Vec::new();
        let waited = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                tokio::select! {
                    event = ev_rx.recv() => {
                        if matches!(event, Some(CaptionEvent::Partial { .. })) {
                            times.push(Instant::now());
                            if times.len() == 2 {
                                break;
                            }
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {
                        let _ = tx.send(Ok(speech(1000, 320))).await;
                    }
                }
            }
        })
        .await;
        assert!(waited.is_ok() && times.len() == 2, "expected two partials, got {}", times.len());
        let gap = times[1].saturating_duration_since(times[0]);
        assert!(gap >= interval / 2, "partials arrived as a burst: {gap:?}");
        assert!(gap <= interval * 8, "partials were not paced by the interval: {gap:?}");
        drop(tx);
        session.stop().await;
    }

    #[tokio::test]
    async fn a_busy_partial_is_skipped_and_the_retry_sees_the_latest_audio() {
        let hold = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));
        let (entered_tx, mut entered_rx) = tokio::sync::mpsc::channel(1);
        let model = Arc::new(HoldFirst { hold: hold.clone(), entered: entered_tx, calls: calls.clone() });
        let p = pipeline(model, LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), entered_rx.recv()).await.expect("partial entered").expect("entered");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let metrics = session.metrics();
                let caught_up = metrics.audio_received_seconds >= 2.0 && metrics.skipped_cycles >= 1;
                if caught_up && calls.load(Ordering::SeqCst) == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a later tick must skip while the first partial still holds the decode");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        hold.store(false, Ordering::SeqCst);
        let retry = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match ev_rx.recv().await {
                    Some(CaptionEvent::Partial { partial_text, .. }) if partial_text == "32000" => return partial_text,
                    Some(_) => {}
                    None => panic!("events ended before the retry partial"),
                }
            }
        })
        .await
        .expect("retry partial of the audio fed while the first decode was busy");
        assert_eq!(retry, "32000");
        tx.send(Ok(silence(1_600))).await.unwrap();
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session.stop().await;
        let events = collect(ev_rx).await;
        assert_eq!(finals(&events), vec![("32000".into(), FinalizeReason::Silence, None)]);
    }

    struct Paced(HoldFirst);
    impl OfflineTranscriber for Paced {
        fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
            self.0.transcribe(samples)
        }
        fn paces_partials(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn a_paced_model_rests_after_a_slow_partial() {
        let hold = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));
        let (entered_tx, mut entered_rx) = tokio::sync::mpsc::channel(1);
        let model = Arc::new(Paced(HoldFirst { hold: hold.clone(), entered: entered_tx, calls: calls.clone() }));
        let p = pipeline(model, LocalVadOptions { partial_interval: Duration::from_millis(20), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), entered_rx.recv()).await.expect("partial entered").expect("entered");
        tokio::time::sleep(Duration::from_millis(600)).await;
        hold.store(false, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1, "no partial right after a slow one");
        tx.send(Ok(silence(1_600))).await.unwrap();
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session.stop().await;
        assert_eq!(finals(&collect(ev_rx).await).len(), 1);
    }

    #[tokio::test]
    async fn a_partial_of_a_closed_segment_is_not_emitted() {
        let hold = Arc::new(AtomicBool::new(true));
        let (entered_tx, mut entered_rx) = tokio::sync::mpsc::channel(1);
        let model = Arc::new(HoldFirst { hold: hold.clone(), entered: entered_tx, calls: Arc::new(AtomicUsize::new(0)) });
        let p = pipeline(model, LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(4, 16_000))).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), entered_rx.recv()).await.expect("partial entered").expect("entered");
        tx.send(Ok(silence(1_600))).await.unwrap();
        // The final is emitted only after the close bumps the partial generation. Release the
        // held decode after that, so a late result cannot be mistaken for a still-open segment.
        let mut events = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let event = ev_rx.recv().await.expect("events ended before the final");
                let closed = matches!(event, CaptionEvent::Final { .. });
                events.push(event);
                if closed {
                    break;
                }
            }
        })
        .await
        .expect("final of the closed segment while its partial decode is still held");
        assert!(events.iter().all(|e| !matches!(e, CaptionEvent::Partial { .. })), "partial before release: {events:?}");
        hold.store(false, Ordering::SeqCst);
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session.stop().await;
        events.extend(collect(ev_rx).await);
        assert!(events.iter().all(|e| !matches!(e, CaptionEvent::Partial { .. })), "stale partial was emitted: {events:?}");
        assert_eq!(finals(&events).len(), 1);
    }

    #[tokio::test]
    async fn finals_follow_segment_order_and_can_carry_a_speaker() {
        let p = pipeline(Arc::new(First), LocalVadOptions { partial_interval: Duration::from_secs(5), ..Default::default() })
            .with_speakers(SpeakerConfig::new(Arc::new(SignEmbedder)));
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        for v in [3, -4] {
            tx.send(Ok(speech(v, 16_000))).await.unwrap();
            tx.send(Ok(silence(1_600))).await.unwrap();
        }
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session.stop().await;
        let got = finals(&collect(ev_rx).await);
        assert_eq!(got[0].0, "3");
        assert_eq!(got[1].0, "-4");
        assert_eq!(got[0].2.as_deref(), Some("S1"));
        assert_eq!(got[1].2.as_deref(), Some("S2"));
    }

    #[tokio::test]
    async fn a_slow_speaker_embedder_never_holds_up_the_audio() {
        use crate::speaker::tests::HeldEmbedder;
        let hold = Arc::new(AtomicBool::new(true));
        let p = pipeline(Arc::new(First), LocalVadOptions { partial_interval: Duration::from_secs(5), ..Default::default() })
            .with_speakers(SpeakerConfig::new(Arc::new(HeldEmbedder(hold.clone()))));
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(2);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            for v in [3, -4, 3, -4] {
                tx.send(Ok(speech(v, 16_000))).await.unwrap();
                tx.send(Ok(silence(1_600))).await.unwrap();
            }
        })
        .await
        .expect("audio intake blocked by speaker labelling");
        hold.store(false, Ordering::SeqCst);
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session.stop().await;
        let got = finals(&collect(ev_rx).await);
        let texts: Vec<&str> = got.iter().map(|g| g.0.as_str()).collect();
        assert_eq!(texts, ["3", "-4", "3", "-4"]);
        let speakers: Vec<Option<&str>> = got.iter().map(|g| g.2.as_deref()).collect();
        assert_eq!(speakers, [Some("S1"), Some("S2"), Some("S1"), Some("S2")]);
    }

    #[tokio::test]
    async fn dictionary_terms_reach_a_prewarmed_session_and_nothing_rewrites_the_result() {
        use kiku_config::{DictionaryProfile, DictionaryStore, Misheard};
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DictionaryStore::open(dir.path(), Default::default()).unwrap());
        let mut profile = store.active_profile("ja");
        profile.id = uuid::Uuid::nil();
        profile.name = "AI".into();
        profile.hotwords = vec!["Gemini".into(), "Claude".into()];
        profile.misheard = vec![Misheard { heard: "ジェミニ".into(), name: "Gemini".into() }];
        let saved: DictionaryProfile = store.upsert(&profile).unwrap();
        store.set_active("ja", saved.id).unwrap();
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = seen.clone();
        let loader: TranscriberLoader = Arc::new(move |options| {
            *recorded.lock().unwrap() = options.hotwords.clone();
            Ok(Arc::new(Fixed("ジェミニとクロード")) as Arc<dyn OfflineTranscriber>)
        });
        let p = LocalVadPipeline::from_prewarmer(
            Arc::new(SpeechRecognizerPrewarmer::new(loader)),
            ThresholdVad::factory(),
            SpeechOptionsProvider::new(SpeechOptions::default()).with_dictionaries(store),
        );
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(2);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(6, 16_000))).await.unwrap();
        session.stop().await;
        drop(tx);
        let events = collect(ev_rx).await;
        // The terms bias the recognizer…
        assert_eq!(*seen.lock().unwrap(), vec!["Gemini".to_string(), "Claude".to_string()]);
        // …and the text it returns is used as it is: no dictionary rule rewrites a caption.
        assert_eq!(finals(&events).first().map(|f| f.0.as_str()), Some("ジェミニとクロード"));
    }

    #[tokio::test]
    async fn stop_flushes_the_open_segment() {
        let p = pipeline(Arc::new(First), Default::default());
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(2);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(6, 16_000))).await.unwrap();
        session.stop().await;
        drop(tx);
        let events = collect(ev_rx).await;
        assert!(events.iter().any(|e| matches!(
            e,
            CaptionEvent::Final { text, reason: FinalizeReason::FlushRequested, .. } if text == "6"
        )));
    }

    #[tokio::test]
    async fn an_empty_or_failed_segment_does_not_stop_the_next_one() {
        let p = pipeline(Arc::new(Fixed("   ")), Default::default());
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(2);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1, 16_000))).await.unwrap();
        tx.send(Ok(silence(1_600))).await.unwrap();
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let metrics = session.metrics();
        session.stop().await;
        let events = collect(ev_rx).await;
        assert!(finals(&events).is_empty());
        assert_eq!(metrics.empty_candidate_count, 1);

        let p = pipeline(Arc::new(Boom), Default::default());
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(2);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1, 16_000))).await.unwrap();
        tx.send(Ok(silence(800))).await.unwrap();
        tx.send(Ok(speech(1, 16_000))).await.unwrap();
        tx.send(Ok(silence(800))).await.unwrap();
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let metrics = session.metrics();
        session.stop().await;
        let events = collect(ev_rx).await;
        assert_eq!(events.iter().filter(|e| matches!(e, CaptionEvent::SegmentFailed { code, .. } if code == "decode_failed")).count(), 2);
        assert_eq!(metrics.failed_segment_count, 2);
        assert!(matches!(events.last(), Some(CaptionEvent::State(CaptionPipelineState::Stopped))));
    }

    #[tokio::test]
    async fn vad_or_model_failure_is_returned_from_start() {
        let p = LocalVadPipeline::new(Arc::new(Len), Arc::new(|| Err(SpeechError::new("vad_missing", "no silero"))));
        let (_tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(1);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        assert_eq!(p.start(rx, "ja", ev_tx).await.err().unwrap().code, "vad_missing");
        assert_eq!(ev_rx.recv().await, Some(CaptionEvent::State(CaptionPipelineState::Starting)));
        assert_eq!(ev_rx.recv().await, Some(CaptionEvent::State(CaptionPipelineState::Faulted)));

        let loader: TranscriberLoader = Arc::new(|_| Err(SpeechError::new("model_not_found", "missing")));
        let p = LocalVadPipeline::from_prewarmer(
            Arc::new(SpeechRecognizerPrewarmer::new(loader)),
            ThresholdVad::factory(),
            SpeechOptionsProvider::new(SpeechOptions::default()),
        );
        let (_tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(1);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        assert_eq!(p.start(rx, "ja", ev_tx).await.err().unwrap().code, "model_not_found");
        assert_eq!(ev_rx.recv().await, Some(CaptionEvent::State(CaptionPipelineState::Starting)));
        assert_eq!(ev_rx.recv().await, Some(CaptionEvent::State(CaptionPipelineState::Faulted)));
    }

    #[tokio::test]
    async fn source_error_faults_the_session() {
        let p = pipeline(Arc::new(Len), Default::default());
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(2);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Err("device lost".into())).await.unwrap();
        session.stop().await;
        let events = collect(ev_rx).await;
        assert!(events.iter().any(|e| matches!(e, CaptionEvent::Faulted { message } if message == "device lost")));
        assert!(matches!(events.last(), Some(CaptionEvent::State(CaptionPipelineState::Faulted))));
        drop(tx);
    }

    #[tokio::test]
    async fn silence_does_not_start_a_partial() {
        let calls = Arc::new(AtomicUsize::new(0));
        struct Count(Arc<AtomicUsize>);
        impl OfflineTranscriber for Count {
            fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(samples.len().to_string())
            }
        }
        let p = pipeline(Arc::new(Count(calls.clone())), LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(silence(32_000))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0, "silence must not be decoded");
        drop(tx);
        session.stop().await;
        let events = collect(ev_rx).await;
        assert!(events.iter().all(|e| !matches!(e, CaptionEvent::Partial { .. } | CaptionEvent::Final { .. })));
    }

    #[tokio::test]
    async fn a_long_sentence_keeps_emitting_partials_without_a_burst() {
        let interval = Duration::from_millis(80);
        let p = pipeline(Arc::new(Len), LocalVadOptions { partial_interval: interval, ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(8);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        // Stay under the detector's 15 s cap so the sentence remains open.
        tx.send(Ok(speech(1000, 8_000))).await.unwrap();
        let mut times = Vec::new();
        let waited = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                tokio::select! {
                    event = ev_rx.recv() => {
                        if matches!(event, Some(CaptionEvent::Partial { .. })) {
                            times.push(Instant::now());
                            if times.len() == 4 {
                                break;
                            }
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {
                        let _ = tx.send(Ok(speech(1000, 320))).await;
                    }
                }
            }
        })
        .await;
        assert!(waited.is_ok() && times.len() == 4, "expected four partials, got {}", times.len());
        for pair in times.windows(2) {
            let gap = pair[1].saturating_duration_since(pair[0]);
            assert!(gap >= interval / 2, "partials arrived as a burst: {gap:?}");
            assert!(gap <= Duration::from_secs(2), "live text froze too long: {gap:?}");
        }
        drop(tx);
        session.stop().await;
    }

    #[tokio::test]
    async fn every_partial_decodes_the_whole_open_sentence() {
        // Partials are single whole-sentence decodes: no tail is spliced onto earlier text, so
        // the live captions never repeat or drop words at a joint.
        let model = Arc::new(Recorded(Mutex::new(Vec::new())));
        let p = pipeline(model.clone(), LocalVadOptions { partial_interval: Duration::from_millis(80), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(8);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        let waited = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                tokio::select! {
                    event = ev_rx.recv() => {
                        if matches!(event, Some(CaptionEvent::Partial { .. })) && model.0.lock().unwrap().len() >= 3 {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {
                        let _ = tx.send(Ok(speech(1000, 320))).await;
                    }
                }
            }
        })
        .await;
        assert!(waited.is_ok(), "expected three partials");
        let lens = model.0.lock().unwrap().clone();
        assert!(lens.len() >= 3, "got {} partials", lens.len());
        // Each later partial covers the whole window since the speech onset (with preroll),
        // so its audio only grows from one partial to the next.
        assert!(lens.windows(2).all(|w| w[1] >= w[0]), "a later partial saw less audio: {lens:?}");
        // 16 000 samples of speech plus 8 000 of preroll: later partials include the first one.
        assert!(lens.iter().all(|&n| n >= 16_000), "a partial skipped the start of the sentence: {lens:?}");
        drop(tx);
        session.stop().await;
    }

    #[tokio::test]
    async fn a_chunk_with_no_new_audio_does_not_start_a_partial() {
        // kick_partial runs for every audio chunk; silence/open speech with no new samples fed
        // since the last partial must not decode again.
        let model = Arc::new(Recorded(Mutex::new(Vec::new())));
        let p = pipeline(model.clone(), LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if matches!(ev_rx.recv().await, Some(CaptionEvent::Partial { .. })) {
                    break;
                }
            }
        })
        .await
        .expect("first partial");
        let after_first = model.0.lock().unwrap().len();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(model.0.lock().unwrap().len(), after_first, "decoded again with no new audio");
        drop(tx);
        session.stop().await;
    }

    #[tokio::test]
    async fn a_slow_machine_still_refreshes_partials_after_each_decode() {
        let delay = Duration::from_millis(120);
        let p = pipeline(Arc::new(Slow(delay)), LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(8);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 8_000))).await.unwrap();
        let mut times = Vec::new();
        let waited = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                tokio::select! {
                    event = ev_rx.recv() => {
                        if matches!(event, Some(CaptionEvent::Partial { .. })) {
                            times.push(Instant::now());
                            if times.len() == 3 {
                                break;
                            }
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {
                        let _ = tx.send(Ok(speech(1000, 320))).await;
                    }
                }
            }
        })
        .await;
        assert!(waited.is_ok() && times.len() == 3, "expected three partials, got {}", times.len());
        for pair in times.windows(2) {
            let gap = pair[1].saturating_duration_since(pair[0]);
            assert!(gap >= delay / 2, "partials arrived as a burst on a slow machine: {gap:?}");
        }
        drop(tx);
        session.stop().await;
    }

    #[tokio::test]
    async fn a_partial_floor_does_not_delay_the_first_partial_of_a_sentence() {
        let p = pipeline(Arc::new(Floor), LocalVadOptions { partial_interval: Duration::from_secs(1), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(8);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        let first = tokio::time::timeout(Duration::from_millis(400), async {
            loop {
                if matches!(ev_rx.recv().await, Some(CaptionEvent::Partial { .. })) {
                    break;
                }
            }
        })
        .await;
        assert!(first.is_ok(), "first partial of the first sentence was delayed by the later-partial floor");
        tx.send(Ok(silence(8_000))).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        let second = tokio::time::timeout(Duration::from_millis(400), async {
            loop {
                if matches!(ev_rx.recv().await, Some(CaptionEvent::Partial { .. })) {
                    break;
                }
            }
        })
        .await;
        assert!(second.is_ok(), "first partial of the next sentence was delayed by the later-partial floor");
        drop(tx);
        session.stop().await;
    }

    /// Refreshes at a steady pace; a final decodes until `hold` is cleared, a partial at once.
    struct Steady(Arc<AtomicBool>);
    impl OfflineTranscriber for Steady {
        fn transcribe(&self, _: &[f32]) -> Result<String, SpeechError> {
            // Bounded, so a failing test ends instead of waiting for this thread forever.
            let started = Instant::now();
            while self.0.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(15) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok("final".into())
        }
        fn transcribe_partial(&self, samples: &[f32]) -> Result<String, SpeechError> {
            Ok(samples.len().to_string())
        }
        fn steady_partials(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn a_steady_model_shows_the_next_sentence_only_after_the_previous_final() {
        let hold = Arc::new(AtomicBool::new(true));
        let p = pipeline(Arc::new(Steady(hold.clone())), LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(8);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), async {
            while !matches!(ev_rx.recv().await, Some(CaptionEvent::Partial { .. })) {}
        })
        .await
        .is_ok());
        // The first sentence closes and the next one starts at once, while its final still decodes.
        tx.send(Ok(silence(8_000))).await.unwrap();
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        // While the final is held, only partials of the first sentence may arrive (16000 samples).
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            while let Some(event) = ev_rx.recv().await {
                match event {
                    CaptionEvent::Final { .. } => panic!("the final is held"),
                    CaptionEvent::Partial { partial_text, .. } => assert_eq!(partial_text, "16000", "the next sentence came before the final"),
                    _ => {}
                }
            }
        })
        .await;
        hold.store(false, Ordering::SeqCst);
        let mut order = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), async {
            while order.len() < 2 {
                match ev_rx.recv().await {
                    Some(CaptionEvent::Final { .. }) => order.push("final"),
                    Some(CaptionEvent::Partial { .. }) => order.push("partial"),
                    _ => {}
                }
            }
        })
        .await
        .expect("a final, then live text of the next sentence");
        assert_eq!(order, ["final", "partial"]);
        // A final that never comes must not silence live text for good.
        hold.store(true, Ordering::SeqCst);
        tx.send(Ok(silence(8_000))).await.unwrap();
        tx.send(Ok(speech(1000, 20_000))).await.unwrap();
        tokio::time::timeout(MAX_FINAL_HOLD + Duration::from_secs(3), async {
            loop {
                match ev_rx.recv().await {
                    Some(CaptionEvent::Partial { partial_text, .. }) if partial_text == "28000" => break,
                    Some(CaptionEvent::Final { .. }) => panic!("the final is held"),
                    _ => {}
                }
            }
        })
        .await
        .expect("live text returns although the final is stuck");
        hold.store(false, Ordering::SeqCst);
        drop(tx);
        session.stop().await;
    }

    #[tokio::test]
    async fn a_hold_that_ended_between_sentences_does_not_shorten_a_later_one() {
        let hold = Arc::new(AtomicBool::new(true));
        let p = pipeline(Arc::new(Steady(hold.clone())), LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(8);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        // Two sentences close while the first final is held, then both finals arrive in silence.
        for _ in 0..2 {
            tx.send(Ok(speech(1000, 16_000))).await.unwrap();
            // Time for the live decode to finish, so the second sentence really starts a hold.
            tokio::time::sleep(Duration::from_millis(200)).await;
            tx.send(Ok(silence(8_000))).await.unwrap();
        }
        hold.store(false, Ordering::SeqCst);
        let mut finals = 0;
        tokio::time::timeout(Duration::from_secs(3), async {
            while finals < 2 {
                finals += usize::from(matches!(ev_rx.recv().await, Some(CaptionEvent::Final { .. })));
            }
        })
        .await
        .expect("both finals");
        tokio::time::sleep(MAX_FINAL_HOLD).await;
        // The next hold must last its full time. The sentence after it is longer, to tell them apart.
        hold.store(true, Ordering::SeqCst);
        tx.send(Ok(speech(1000, 16_000))).await.unwrap();
        tx.send(Ok(silence(8_000))).await.unwrap();
        tx.send(Ok(speech(1000, 20_000))).await.unwrap();
        let early = tokio::time::timeout(MAX_FINAL_HOLD / 2, async {
            loop {
                if let Some(CaptionEvent::Partial { partial_text, .. }) = ev_rx.recv().await
                    && partial_text == "28000"
                {
                    break;
                }
            }
        })
        .await;
        assert!(early.is_err(), "live text was released early");
        hold.store(false, Ordering::SeqCst);
        drop(tx);
        session.stop().await;
    }

    #[tokio::test]
    async fn stop_while_a_partial_runs_still_emits_the_final() {
        let hold = Arc::new(AtomicBool::new(true));
        let (entered_tx, mut entered_rx) = tokio::sync::mpsc::channel(1);
        let model = Arc::new(HoldFirst { hold: hold.clone(), entered: entered_tx, calls: Arc::new(AtomicUsize::new(0)) });
        let p = pipeline(model, LocalVadOptions { partial_interval: Duration::from_millis(40), ..Default::default() });
        let (tx, rx) = mpsc::channel::<Result<Arc<[i16]>, String>>(4);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        tx.send(Ok(speech(6, 16_000))).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), entered_rx.recv()).await.expect("partial entered").expect("entered");
        let stop = tokio::spawn(async move { session.stop().await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        hold.store(false, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(3), stop).await.expect("stop finished").unwrap();
        drop(tx);
        let events = collect(ev_rx).await;
        assert_eq!(finals(&events), vec![("16000".into(), FinalizeReason::FlushRequested, None)]);
    }

    #[test]
    fn ring_drops_audio_older_than_its_capacity() {
        let mut log = AudioLog::new(4);
        log.push(&[1, 2, 3]);
        log.push(&[4, 5]);
        assert_eq!(log.slice(0, 10), vec![2, 3, 4, 5]);
        assert_eq!(log.origin, 1);
        assert!(log.slice(0, 1).is_empty());
    }
}
