//! Local realtime captions on a streaming model (Japanese: Nemotron 3.5 ASR streaming, 560 ms
//! chunks; English: Nemotron Speech Streaming EN, 560 ms; Chinese: X-ASR zh-en streaming, 160 ms).
//! Same VAD, same events as the segment pipeline in [`crate::pipeline`]; the text is decoded
//! while it is spoken instead of once per closed segment.
//!
//! * **Stream lifecycle.** When the VAD turns to speech, a stream is opened and fed the recent
//!   audio from the onset minus [`PREROLL`], then every new chunk. Each decoded chunk that changes
//!   the text is a [`CaptionEvent::Partial`]. When the VAD closes the segment, the stream gets
//!   trailing silence and end-of-input, and its text is the [`CaptionEvent::Final`] (segment
//!   times, speaker label, language). Speech that never becomes a segment (shorter than the VAD
//!   minimum) is dropped with its stream.
//! * **Commits while the stream runs.** A speaker who does not pause for the VAD's 500 ms keeps
//!   one segment open for 15 s or more, and finals (which the translation waits for) would come
//!   that late. So the start of the stream's text is finalized early, while the same stream goes
//!   on (restarting it would lose its left context and, at a false pause, split a word between
//!   two streams):
//!   - *Sentence ends.* Once the uncommitted audio is [`COMMIT_MIN_OPEN`] long, the text up to the
//!     last sentence-end mark (`。？！?!`, `. `) that was already there in the previous chunk and
//!     has text after it is a final ([`FinalizeReason::PunctuationStable`]). Nemotron Japanese and
//!     English and X-ASR write punctuation; their text only grows (greedy and beam search keep
//!     the emitted tokens), so committed text never changes.
//!   - *Pauses.* With [`crate::pause`] on (the "split long speech" setting), a short pause in
//!     uncommitted audio longer than 5 s (300 ms; after 10 s, 200 ms) commits the text of the
//!     tokens emitted before it, by the tokens' times, once the stream has decoded past it
//!     ([`FinalizeReason::Silence`]).
//!
//!   A commit's times come from the token times (in proportion to the characters when the tokens
//!   do not spell the text); its speaker is labeled from its own audio, and the segment's final
//!   is the text after the commits, labeled from the audio after them. Partials show only the
//!   uncommitted text.
//! * **Cuts while speech continues** (the VAD's maximum length, 15 s, the backstop for speech
//!   with no pause). The continuing speech gets a new stream starting at the cut, after
//!   [`CUT_LEAD`] of silence so it does not start on a syllable. A cut at or after the audio the
//!   stream has heard closes the stream there. A cut in audio the stream has already heard would
//!   split the stream's text in the middle of a word, so that piece is decoded again as one
//!   utterance instead (a stream that has already committed text is finished instead, so its
//!   commits are not decoded twice), and the new stream catches up from the cut.
//! * **Threads.** All decoding runs on one blocking thread per session, fed through an unbounded
//!   queue, in order; the audio loop never waits for it. Partials and commits of a stream arrive
//!   before its final. Speaker labels are computed from the segment audio as in the segment
//!   pipeline, on their own task ([`LabelQueue`], in submission order): the audio loop never
//!   waits for an embedding either. A final or commit is held until its label is in, and the
//!   events after it wait behind it, so the order is kept. A decoder that falls behind real time
//!   (backlog over 20 s) is logged; the audio is queued, never dropped.

use crate::engines::{i16_to_f32, OfflineTranscriber, RecognizerStream, SpeechSegment, VoiceActivityDetector};
use crate::pipeline::{
    lock, samples_of, AudioLog, CaptionEvent, CaptionPipelineState, FinalizeReason, LocalShared, PREROLL,
};
use crate::pause::PauseTracker;
use crate::sentence::{half_units, remainder, CLOSERS, STRONG_END};
use crate::speaker::{LabelQueue, SpeakerLabeler};
use crate::{SpeechError, SAMPLE_RATE};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

enum Command {
    /// A stream whose first sample is absolute sample `from`. `lead`: it opens at a cut, right
    /// before the next speech, so it first gets [`CUT_LEAD`] of silence.
    Open { id: u64, from: u64, lead: bool },
    Audio { id: u64, samples: Vec<f32> },
    /// End of input: the stream's final text.
    Close { id: u64 },
    Discard { id: u64 },
    /// A pause in the stream's speech (absolute samples: where it began, where it was reported).
    /// Once the stream has decoded past it, the text of the tokens emitted before `at` is
    /// committed.
    Pause { id: u64, start: u64, at: u64 },
    /// A segment decoded as one utterance: no stream was open for it, or `stream` had already
    /// heard past the cut (and is dropped). A stream that has already committed sentences is
    /// finished instead, so they are not decoded twice.
    Whole { id: u64, samples: Arc<[f32]>, stream: Option<u64> },
}

enum Decoded {
    /// The stream's text after what it has committed.
    Partial { id: u64, text: String },
    /// The start of an open stream's uncommitted text, closed by sentence-end punctuation or a
    /// pause: a final of its own. Absolute samples.
    Commit { id: u64, text: String, start: u64, end: u64, reason: FinalizeReason },
    Final { id: u64, result: Result<String, SpeechError>, elapsed: Duration },
}

/// The open stream: its id, the absolute sample index it started at and the one it has been fed
/// up to.
struct Open {
    id: u64,
    from: u64,
    fed_to: u64,
    /// Where its audio not yet committed at a pause starts.
    since: u64,
}

/// A closed segment waiting for its final text.
struct Pending {
    id: u64,
    start: Duration,
    end: Duration,
    /// Its speaker label's ticket in the [`LabelQueue`].
    label: Option<u64>,
    flushed: bool,
    samples: u64,
    closed_at: Instant,
    /// The stream whose text this final finishes (its commits came before).
    stream: Option<u64>,
}

/// An event decoded but not yet sent: finals wait for their speaker label, and everything after
/// a waiting final waits behind it, so events keep their order.
enum Out {
    Partial(String),
    /// Absolute samples.
    Commit { text: String, start: u64, end: u64, reason: FinalizeReason, label: Option<u64> },
    Final { done: Pending, result: Result<String, SpeechError>, elapsed: Duration },
}

impl Out {
    fn label(&self) -> Option<u64> {
        match self {
            Self::Partial(_) => None,
            Self::Commit { label, .. } => *label,
            Self::Final { done, .. } => done.label,
        }
    }
}

pub(crate) struct StreamWorker {
    pub vad: Box<dyn VoiceActivityDetector>,
    labels: Option<LabelQueue>,
    pub events: mpsc::UnboundedSender<CaptionEvent>,
    pub cancel: CancellationToken,
    pub shared: Arc<LocalShared>,
    pub stop_timeout: Duration,
    pub language: String,
    log: AudioLog,
    fed: u64,
    open: Option<Open>,
    next_id: u64,
    commands: Option<std::sync::mpsc::Sender<Command>>,
    results: mpsc::UnboundedReceiver<Decoded>,
    abandon: Arc<AtomicBool>,
    pending: VecDeque<Pending>,
    flushing: bool,
    last_final_end: Duration,
    /// Streams that committed sentences: where the last commit ends (absolute sample).
    committed_to: HashMap<u64, u64>,
    pauses: Option<PauseTracker>,
    /// Decoded events not sent yet, and the speaker labels that have arrived (by ticket).
    outbox: VecDeque<Out>,
    labels_in: HashMap<u64, Option<String>>,
    /// When the decoder backlog was last reported.
    backlog_warned: Option<Instant>,
}

/// A decoder backlog this long (the recognizer is slower than real time) is logged.
const BACKLOG_WARN: Duration = Duration::from_secs(20);
const BACKLOG_WARN_EVERY: Duration = Duration::from_secs(30);

impl StreamWorker {
    /// Starts the decoding thread (and the speaker labelling task). `ring` is the audio kept for
    /// the preroll and the catch-up after a cut, in samples.
    #[allow(clippy::too_many_arguments)] // one call site, the session's parts
    pub(crate) fn new(
        model: Arc<dyn OfflineTranscriber>,
        vad: Box<dyn VoiceActivityDetector>,
        speakers: Option<SpeakerLabeler>,
        events: mpsc::UnboundedSender<CaptionEvent>,
        cancel: CancellationToken,
        shared: Arc<LocalShared>,
        stop_timeout: Duration,
        language: String,
        ring: usize,
        pauses: Option<PauseTracker>,
    ) -> Self {
        let (commands, rx) = std::sync::mpsc::channel();
        let (tx, results) = mpsc::unbounded_channel();
        let abandon = Arc::new(AtomicBool::new(false));
        let decoder = Decoder { model, results: tx, shared: shared.clone(), abandon: abandon.clone() };
        tokio::task::spawn_blocking(move || decoder.run(rx));
        let labels = speakers.map(|l| LabelQueue::start(l, shared.label_ms.clone()));
        Self {
            vad,
            labels,
            events,
            cancel,
            shared,
            stop_timeout,
            language,
            log: AudioLog::new(ring),
            fed: 0,
            open: None,
            next_id: 0,
            commands: Some(commands),
            results,
            abandon,
            pending: VecDeque::new(),
            flushing: false,
            last_final_end: Duration::ZERO,
            committed_to: HashMap::new(),
            pauses,
            outbox: VecDeque::new(),
            labels_in: HashMap::new(),
            backlog_warned: None,
        }
    }

    /// The audio loop. Nothing in it waits for decoding or speaker labelling: those run on their
    /// own thread / task and come back as messages, so the audio queue is always drained.
    pub(crate) async fn run<E: std::fmt::Display>(mut self, mut audio: mpsc::Receiver<Result<Arc<[i16]>, E>>) {
        self.emit(CaptionEvent::State(CaptionPipelineState::Running));
        let mut faulted = false;
        loop {
            tokio::select! {
                biased;
                decoded = self.results.recv() => {
                    let t = Instant::now();
                    match decoded {
                        Some(d) => self.on_decoded(d),
                        None => {
                            self.fault("the local recognizer stopped".into());
                            faulted = true;
                            break;
                        }
                    }
                    self.note_stall(t);
                }
                label = next_label(&mut self.labels) => {
                    let t = Instant::now();
                    self.on_label(label);
                    self.note_stall(t);
                }
                item = audio.recv() => {
                    let t = Instant::now();
                    match item {
                        None => break,
                        Some(Ok(samples)) => self.feed(&samples),
                        Some(Err(e)) => {
                            self.fault(e.to_string());
                            faulted = true;
                            break;
                        }
                    }
                    self.note_stall(t);
                }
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

    /// Records how long the loop was away from the audio queue.
    fn note_stall(&self, since: Instant) {
        let ms = since.elapsed().as_millis() as u64;
        let mut m = lock(&self.shared.metrics);
        m.max_audio_stall_ms = m.max_audio_stall_ms.max(ms);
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
        let pcm = i16_to_f32(samples);
        let vad_started = Instant::now();
        self.vad.accept(&pcm);
        lock(&self.shared.metrics).vad_ms += vad_started.elapsed().as_millis() as u64;
        self.take_segments(chunk_start);
        self.track_pauses(&pcm);
        self.warn_backlog();
    }

    /// The recognizer may be slower than real time (a slow or busy CPU): its queue then grows
    /// and captions come later and later, but no audio is lost. That is logged, rate-limited.
    fn warn_backlog(&mut self) {
        let outstanding = lock(&self.shared.audio).outstanding;
        if outstanding < samples_of(BACKLOG_WARN) || self.backlog_warned.is_some_and(|t| t.elapsed() < BACKLOG_WARN_EVERY) {
            return;
        }
        self.backlog_warned = Some(Instant::now());
        let rtf = lock(&self.shared.metrics).rtf;
        tracing::warn!(
            backlog_s = outstanding as f64 / f64::from(SAMPLE_RATE),
            rtf,
            "local recognizer is behind real time; captions are delayed (no audio is dropped)"
        );
    }

    /// Feeds the pause detector; a pause that commits the open stream's text is sent to it.
    fn track_pauses(&mut self, pcm: &[f32]) {
        let Some(tracker) = self.pauses.as_mut() else { return };
        let since = self.open.as_ref().map(|o| o.since.max(self.committed_to.get(&o.id).copied().unwrap_or(0)));
        let Some(pause) = tracker.accept(pcm, since) else { return };
        let Some(open) = self.open.as_mut() else { return };
        open.since = pause.at;
        let id = open.id;
        self.send(Command::Pause { id, start: pause.start, at: pause.at });
    }

    /// Closes the streams of the segments the detector has closed, then opens / feeds / drops the
    /// stream of the open speech.
    fn take_segments(&mut self, chunk_start: u64) {
        let mut closed = Vec::new();
        while let Some(segment) = self.vad.pop() {
            if !segment.samples.is_empty() {
                closed.push(segment);
            }
        }
        let speech = self.vad.is_speech();
        let count = closed.len();
        let mut last_end = None;
        for (i, segment) in closed.into_iter().enumerate() {
            // Speech goes on after this segment: a cut, not the end of the utterance.
            let cut = speech || i + 1 < count;
            last_end = Some(samples_of(segment.end()));
            self.close(segment, cut);
        }
        if speech {
            if self.open.is_none() {
                let from = last_end.unwrap_or_else(|| chunk_start.saturating_sub(samples_of(PREROLL)));
                let id = self.next_id();
                self.send(Command::Open { id, from, lead: last_end.is_some() });
                self.open = Some(Open { id, from, fed_to: from, since: from });
            }
        } else if let Some(open) = self.open.take() {
            // Speech that never became a segment (shorter than the VAD minimum).
            self.send(Command::Discard { id: open.id });
            lock(&self.shared.audio).discarded += open.fed_to.saturating_sub(open.from);
        }
        let end = self.fed;
        self.feed_open(end);
    }

    /// Sends the open stream the audio it has not heard, up to `end`.
    fn feed_open(&mut self, end: u64) {
        let Some(open) = self.open.as_mut() else { return };
        if end <= open.fed_to {
            return;
        }
        let pcm = self.log.slice(open.fed_to, end);
        open.fed_to = end;
        if pcm.is_empty() {
            return;
        }
        let id = open.id;
        lock(&self.shared.audio).outstanding += pcm.len() as u64;
        self.send(Command::Audio { id, samples: i16_to_f32(&pcm) });
    }

    fn close(&mut self, segment: SpeechSegment, cut: bool) {
        let (start, end) = (segment.start, segment.end());
        let end_sample = samples_of(end);
        let samples: Arc<[f32]> = segment.samples.into();
        let stream = self.open.as_ref().map(|o| o.id);
        let id = match self.open.take() {
            Some(open) if !cut || open.fed_to <= end_sample => {
                self.open = Some(open);
                self.feed_open(end_sample);
                let open = self.open.take().expect("just put back");
                self.send(Command::Close { id: open.id });
                open.id
            }
            other => {
                let id = self.next_id();
                lock(&self.shared.audio).outstanding += samples.len() as u64;
                self.send(Command::Whole { id, samples: samples.clone(), stream: other.map(|o| o.id) });
                id
            }
        };
        let closed_at = Instant::now();
        let n = samples.len() as u64;
        // Committed sentences were labeled with their own audio: the rest is labeled alone.
        let skip = stream
            .and_then(|s| self.committed_to.get(&s))
            .map_or(0, |&to| (to.saturating_sub(samples_of(start)) as usize).min(samples.len()));
        let label = self.labels.as_mut().map(|q| q.submit(if skip == 0 { samples } else { samples[skip..].into() }));
        self.pending.push_back(Pending { id, start, end, label, flushed: self.flushing, samples: n, closed_at, stream });
    }

    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    fn on_decoded(&mut self, decoded: Decoded) {
        match decoded {
            Decoded::Partial { id, text } => {
                // The open stream, or a closed one still finishing. Not a stream dropped at a cut
                // (its piece is decoded again) or with speech too short for a segment.
                if self.open.as_ref().is_some_and(|o| o.id == id) || self.pending.iter().any(|p| p.id == id) {
                    self.push_out(Out::Partial(text));
                }
            }
            Decoded::Commit { id, text, start, end, reason } => {
                // The open stream, or a closed one still finishing (also one finished in place of
                // a whole decode).
                if !(self.open.as_ref().is_some_and(|o| o.id == id) || self.pending.iter().any(|p| p.stream == Some(id))) {
                    return;
                }
                self.committed_to.insert(id, end);
                let label = match self.labels.as_mut() {
                    Some(q) => Some(q.submit(i16_to_f32(&self.log.slice(start, end)).into())),
                    None => None,
                };
                self.push_out(Out::Commit { text, start, end, reason, label });
            }
            Decoded::Final { id, result, elapsed } => {
                // Finals come back in command order, so the front is this one; anything older
                // without a final was lost with a failed decoder and is skipped.
                while let Some(front) = self.pending.pop_front() {
                    if front.id == id {
                        if let Some(stream) = front.stream {
                            self.committed_to.remove(&stream);
                        }
                        lock(&self.shared.audio).finalized += front.samples;
                        self.push_out(Out::Final { done: front, result, elapsed });
                        return;
                    }
                }
            }
        }
    }

    /// A speaker label arrived (`None`: the labelling task ended; nothing waits for it any more).
    fn on_label(&mut self, label: Option<(u64, Option<String>)>) {
        match label {
            Some((ticket, label)) => {
                self.labels_in.insert(ticket, label);
            }
            None => self.labels = None,
        }
        self.flush_outbox();
    }

    fn push_out(&mut self, out: Out) {
        // Only the newest partial matters while older events wait.
        if matches!(out, Out::Partial(_)) && matches!(self.outbox.back(), Some(Out::Partial(_))) {
            self.outbox.pop_back();
        }
        self.outbox.push_back(out);
        self.flush_outbox();
    }

    /// Sends the events at the front of the outbox whose labels are in.
    fn flush_outbox(&mut self) {
        while let Some(front) = self.outbox.front() {
            let speaker = match front.label() {
                None => None,
                Some(ticket) => match self.labels_in.remove(&ticket) {
                    Some(label) => label,
                    None if self.labels.is_none() => None,
                    None => break,
                },
            };
            let out = self.outbox.pop_front().expect("front");
            self.send_out(out, speaker);
        }
    }

    fn send_out(&mut self, out: Out, speaker: Option<String>) {
        match out {
            Out::Partial(text) => self.emit(CaptionEvent::Partial { partial_text: text, stable_text: String::new() }),
            Out::Commit { text, start, end, reason, .. } => self.emit_commit(text, start, end, reason, speaker),
            Out::Final { done, result, elapsed } => self.emit_final(done, result, elapsed, speaker),
        }
    }

    fn emit_commit(&mut self, text: String, start: u64, end: u64, reason: FinalizeReason, speaker: Option<String>) {
        let latency_ms = self.fed.saturating_sub(end) * 1000 / u64::from(SAMPLE_RATE);
        {
            let mut m = lock(&self.shared.metrics);
            m.final_count += 1;
            m.final_latency_ms = latency_ms;
            m.final_latency_total_ms += latency_ms;
        }
        let start = time_of(start).max(self.last_final_end);
        let end = time_of(end).max(start);
        self.last_final_end = end;
        self.emit(CaptionEvent::Final {
            text,
            start,
            end,
            reason,
            speaker,
            language: self.language.clone(),
        });
    }

    fn emit_final(&mut self, done: Pending, result: Result<String, SpeechError>, elapsed: Duration, speaker: Option<String>) {
        let mut m = lock(&self.shared.metrics);
        m.last_inference_ms = elapsed.as_millis() as u64;
        match result {
            Ok(text) => {
                let text = text.trim();
                if text.is_empty() {
                    m.empty_candidate_count += 1;
                    return;
                }
                let latency_ms = done.closed_at.elapsed().as_millis() as u64;
                m.final_count += 1;
                m.final_latency_ms = latency_ms;
                m.final_latency_total_ms += latency_ms;
                drop(m);
                let start = done.start.max(self.last_final_end);
                let end = done.end.max(start);
                self.last_final_end = end;
                let reason = if done.flushed { FinalizeReason::FlushRequested } else { FinalizeReason::Silence };
                self.emit(CaptionEvent::Final {
                    text: text.to_string(),
                    start,
                    end,
                    reason,
                    speaker,
                    language: self.language.clone(),
                });
            }
            Err(e) => {
                m.failed_segment_count += 1;
                drop(m);
                tracing::warn!(code = %e.code, "local segment transcription failed; segment dropped");
                self.emit(CaptionEvent::SegmentFailed { start: done.start, end: done.end, code: e.code, message: e.message });
            }
        }
    }

    async fn finish(&mut self, faulted: bool) {
        self.vad.flush();
        self.flushing = true;
        let fed = self.fed;
        self.take_segments(fed);
        if let Some(open) = self.open.take() {
            self.send(Command::Discard { id: open.id });
        }
        // Closing the queue ends the decoding thread once it has worked through it.
        self.commands = None;
        self.wait_finals().await;
        self.emit(CaptionEvent::State(if faulted { CaptionPipelineState::Faulted } else { CaptionPipelineState::Stopped }));
    }

    /// Takes the decoder's remaining results and their speaker labels until both end, bounded by
    /// the stop timeout once a stop was requested.
    async fn wait_finals(&mut self) {
        let cancel = self.cancel.clone();
        let timeout = self.stop_timeout;
        let deadline = async move {
            cancel.cancelled().await;
            tokio::time::sleep(timeout).await;
        };
        tokio::pin!(deadline);
        let mut decoding = true;
        while decoding || !self.outbox.is_empty() {
            tokio::select! {
                biased;
                decoded = self.results.recv(), if decoding => match decoded {
                    Some(d) => self.on_decoded(d),
                    None => {
                        decoding = false;
                        // Every utterance has been submitted: the labelling task ends after them.
                        if let Some(q) = self.labels.as_mut() {
                            q.close();
                        }
                    }
                },
                label = next_label(&mut self.labels) => self.on_label(label),
                _ = &mut deadline => break,
            }
        }
        // Text already decoded is sent even if its label did not come in time.
        if !self.outbox.is_empty() {
            self.labels = None;
            self.flush_outbox();
        }
        if self.pending.is_empty() {
            return;
        }
        self.abandon.store(true, Ordering::SeqCst);
        tracing::warn!(abandoned = self.pending.len(), "stop timed out; outstanding local segments were abandoned");
        let lost: u64 = self.pending.drain(..).map(|p| p.samples).sum();
        let mut a = lock(&self.shared.audio);
        a.outstanding = 0;
        a.discarded += lost;
    }

    fn emit(&self, event: CaptionEvent) {
        let _ = self.events.send(event);
    }
}

/// The next speaker label; never resolves without a labelling task.
async fn next_label(labels: &mut Option<LabelQueue>) -> Option<(u64, Option<String>)> {
    match labels {
        Some(q) => q.results.recv().await,
        None => std::future::pending().await,
    }
}

/// The decoding thread: one stream at a time, commands in order.
struct Decoder {
    model: Arc<dyn OfflineTranscriber>,
    results: mpsc::UnboundedSender<Decoded>,
    shared: Arc<LocalShared>,
    abandon: Arc<AtomicBool>,
}

struct Current {
    id: u64,
    /// Absolute sample of the stream's first sample.
    from: u64,
    /// Samples fed so far.
    heard: u64,
    /// `Err` once opening or decoding failed: the stream's final reports it.
    stream: Result<Box<dyn RecognizerStream>, SpeechError>,
    text: String,
    /// The start of the stream's text already sent as finals.
    committed: String,
    /// Samples (from `from`) the committed text covers.
    committed_to: u64,
    /// The uncommitted text after the previous chunk.
    open_text: String,
    /// A pause to commit at once the stream has decoded past it: where it began and where it
    /// was reported (samples from `from`).
    pause: Option<(u64, u64)>,
}

impl Current {
    fn uncommitted<'a>(&self, full: &'a str) -> &'a str {
        remainder(full, &self.committed)
    }
}

impl Decoder {
    fn run(self, commands: std::sync::mpsc::Receiver<Command>) {
        let mut current: Option<Current> = None;
        let mut busy = Duration::ZERO;
        let mut decoded_samples = 0u64;
        for command in commands {
            if self.abandon.load(Ordering::SeqCst) {
                break;
            }
            match command {
                Command::Open { id, from, lead } => {
                    let lead = if lead { samples_of(CUT_LEAD) } else { 0 };
                    let mut stream = self.model.open_stream();
                    if lead > 0
                        && let Ok(s) = stream.as_mut()
                        && let Err(e) = s.accept(&vec![0.0; lead as usize])
                    {
                        stream = Err(e);
                    }
                    current = Some(Current {
                        id,
                        // Token times count the silence too.
                        from: from.saturating_sub(lead),
                        heard: lead,
                        committed_to: lead,
                        stream,
                        text: String::new(),
                        committed: String::new(),
                        open_text: String::new(),
                        pause: None,
                    });
                }
                Command::Audio { id, samples } => {
                    let n = samples.len() as u64;
                    let started = Instant::now();
                    if let Some(c) = current.as_mut().filter(|c| c.id == id)
                        && let Ok(stream) = c.stream.as_mut()
                    {
                        match stream.accept(&samples) {
                            Ok(text) => {
                                c.heard += n;
                                let mut committed = self.commit(c, &text);
                                if let Some((start, at)) = c.pause
                                    && past_pause(c, at)
                                {
                                    c.pause = None;
                                    committed |= self.commit_at_pause(c, &text, start, at);
                                }
                                if committed || text != c.text {
                                    let open = c.uncommitted(&text).trim().to_string();
                                    c.text = text;
                                    let mut m = lock(&self.shared.metrics);
                                    m.partial_count += 1;
                                    m.partial_latency_ms = started.elapsed().as_millis() as u64;
                                    drop(m);
                                    let _ = self.results.send(Decoded::Partial { id, text: open });
                                }
                            }
                            Err(e) => c.stream = Err(e),
                        }
                    }
                    busy += started.elapsed();
                    decoded_samples += n;
                    self.decoded(n, busy, decoded_samples);
                }
                Command::Close { id } => {
                    let started = Instant::now();
                    let result = match current.take() {
                        Some(c) if c.id == id => finish(c),
                        other => {
                            current = other;
                            Err(SpeechError::new("internal", "no open stream to close"))
                        }
                    };
                    let elapsed = started.elapsed();
                    busy += elapsed;
                    self.decoded(0, busy, decoded_samples);
                    let _ = self.results.send(Decoded::Final { id, result, elapsed });
                }
                Command::Discard { id } => {
                    if current.as_ref().is_some_and(|c| c.id == id) {
                        current = None;
                    }
                }
                Command::Pause { id, start, at } => {
                    if let Some(c) = current.as_mut().filter(|c| c.id == id) {
                        c.pause = Some((start.saturating_sub(c.from), at.saturating_sub(c.from)));
                    }
                }
                Command::Whole { id, samples, stream } => {
                    let started = Instant::now();
                    let dropped = match current.take() {
                        Some(c) if Some(c.id) == stream => Some(c),
                        other => {
                            current = other;
                            None
                        }
                    };
                    let result = match dropped {
                        Some(c) if !c.committed.is_empty() => finish(c),
                        _ => self.model.open_stream().and_then(|mut s| {
                            s.accept(&samples)?;
                            s.finish()
                        }),
                    };
                    let elapsed = started.elapsed();
                    busy += elapsed;
                    decoded_samples += samples.len() as u64;
                    self.decoded(samples.len() as u64, busy, decoded_samples);
                    let _ = self.results.send(Decoded::Final { id, result, elapsed });
                }
            }
        }
    }

    /// Commits the sentences the stream's uncommitted text has closed, if it may: sends them as a
    /// [`Decoded::Commit`] and returns true.
    fn commit(&self, c: &mut Current, full: &str) -> bool {
        let open = c.uncommitted(full);
        let long_enough = c.heard.saturating_sub(c.committed_to) >= samples_of(COMMIT_MIN_OPEN);
        let Some(cut) = long_enough.then(|| commit_point(&c.open_text, open)).flatten() else {
            c.open_text = open.to_string();
            return false;
        };
        let end_byte = full.len() - open.len() + cut;
        let tokens = c.stream.as_ref().map(|s| s.token_times()).unwrap_or_default();
        let (start, end) = commit_span(&tokens, full, full.len() - open.len(), end_byte, c.heard);
        let start = start.clamp(c.committed_to, c.heard);
        let end = end.clamp(start, c.heard);
        let text = open[..cut].trim().to_string();
        let _ = self.results.send(Decoded::Commit { id: c.id, text, start: c.from + start, end: c.from + end, reason: FinalizeReason::PunctuationStable });
        c.committed = full[..end_byte].to_string();
        c.committed_to = end;
        c.open_text = open[cut..].to_string();
        true
    }

    /// Commits the text of the tokens emitted before a pause (`start`..`at`, samples from the
    /// stream's start). Nothing when the tokens do not spell the text or nothing new came before
    /// it.
    fn commit_at_pause(&self, c: &mut Current, full: &str, start: u64, at: u64) -> bool {
        let open = c.uncommitted(full);
        let base = full.len() - open.len();
        let tokens = c.stream.as_ref().map(|s| s.token_times()).unwrap_or_default();
        let Some(end_byte) = text_before(&tokens, full, at) else { return false };
        if end_byte <= base || full[base..end_byte].trim().is_empty() {
            return false;
        }
        let (piece_start, _) = commit_span(&tokens, full, base, end_byte, c.heard);
        let piece_start = piece_start.clamp(c.committed_to, c.heard);
        let end = start.clamp(piece_start, c.heard);
        let text = full[base..end_byte].trim().to_string();
        let _ = self.results.send(Decoded::Commit { id: c.id, text, start: c.from + piece_start, end: c.from + end, reason: FinalizeReason::Silence });
        c.committed = full[..end_byte].to_string();
        c.committed_to = end;
        c.open_text = full[end_byte..].to_string();
        true
    }

    /// `n` queued samples were decoded; `busy` / `total` is the session's real-time factor.
    fn decoded(&self, n: u64, busy: Duration, total: u64) {
        {
            let mut a = lock(&self.shared.audio);
            a.outstanding = a.outstanding.saturating_sub(n);
        }
        if total > 0 {
            lock(&self.shared.metrics).rtf = busy.as_secs_f64() / (total as f64 / f64::from(SAMPLE_RATE));
        }
    }
}

/// Ends a stream: its text after what it committed.
fn finish(c: Current) -> Result<String, SpeechError> {
    let committed = c.committed;
    c.stream.and_then(|mut s| s.finish()).map(|full| remainder(&full, &committed).trim().to_string())
}

/// Silence fed to a stream that opens at a cut (a pause the VAD did not close the segment at),
/// so it does not start on the next syllable (file transcription pads every segment the same way).
const CUT_LEAD: Duration = Duration::from_millis(500);

/// A pause is committed once the stream emits a token after it, or at the latest once it has
/// heard this much past it, so the tokens before it have been emitted (a Nemotron chunk is
/// 560 ms).
const PAUSE_SETTLE: Duration = Duration::from_millis(800);

/// Sentences are committed only once the stream's uncommitted audio is this long: a short
/// utterance ends soon anyway and stays one caption.
const COMMIT_MIN_OPEN: Duration = Duration::from_secs(3);
/// A committed piece is at least this long (half units: 4 CJK characters).
const COMMIT_MIN_UNITS: usize = 8;
/// Characters that must follow a sentence end before it is committed (the text near the end of
/// a streaming result can still change).
const COMMIT_MIN_AFTER: usize = 2;
/// A token is emitted a little after its sound starts.
const COMMIT_LEAD: f32 = 0.3;

/// The byte end in `open` (the uncommitted text) of the last sentence that may be committed:
/// closed by a sentence-end mark (with repeated marks and closing quotes), already there in the
/// previous chunk's text `prev`, followed by at least [`COMMIT_MIN_AFTER`] characters, and at
/// least [`COMMIT_MIN_UNITS`] long.
fn commit_point(prev: &str, open: &str) -> Option<usize> {
    let chars: Vec<(usize, char)> = open.char_indices().collect();
    let mut best = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].1;
        let is_end = (STRONG_END.contains(&c) && c != '…') || (c == '.' && chars.get(i + 1).is_some_and(|(_, n)| n.is_whitespace()));
        if !is_end {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < chars.len() && (STRONG_END.contains(&chars[j].1) || CLOSERS.contains(&chars[j].1)) {
            j += 1;
        }
        let end = chars.get(j).map_or(open.len(), |(b, _)| *b);
        let after = open[end..].chars().filter(|c| !c.is_whitespace()).count();
        if after >= COMMIT_MIN_AFTER && half_units(&open[..end]) >= COMMIT_MIN_UNITS && prev.starts_with(&open[..end]) {
            best = Some(end);
        }
        i = j;
    }
    best
}

fn visible(s: &str) -> usize {
    s.chars().filter(|c| !c.is_whitespace() && *c != '\u{2581}').count()
}

/// The span of the piece `full[from_byte..end_byte]` in samples from the stream's first sample:
/// from the token times when the tokens spell the text (it starts a little before its first
/// token and ends between its last token, the sentence end, and the next one); else `heard` in
/// proportion to the characters.
fn commit_span(tokens: &[(String, f32)], full: &str, from_byte: usize, end_byte: usize, heard: u64) -> (u64, u64) {
    let (before, upto, total) = (visible(&full[..from_byte]), visible(&full[..end_byte]), visible(full).max(1));
    let to_samples = |t: f32| (f64::from(t.max(0.0)) * f64::from(SAMPLE_RATE)) as u64;
    if tokens.iter().map(|(t, _)| visible(t)).sum::<usize>() == total {
        let mut seen = 0;
        let mut start = None;
        for (i, (token, at)) in tokens.iter().enumerate() {
            seen += visible(token);
            if start.is_none() && seen > before {
                start = Some(to_samples(at - COMMIT_LEAD));
            }
            if seen >= upto {
                let end = match tokens.get(i + 1) {
                    Some((_, next)) if next >= at => (at + next) / 2.0,
                    _ => *at,
                };
                return (start.unwrap_or(0), to_samples(end));
            }
        }
    }
    (heard * before as u64 / total as u64, heard * upto as u64 / total as u64)
}

/// True once the stream has decoded past a pause reported at `at` (samples from its start): it
/// emitted a token after it, or heard [`PAUSE_SETTLE`] more.
fn past_pause(c: &Current, at: u64) -> bool {
    if c.heard >= at + samples_of(PAUSE_SETTLE) {
        return true;
    }
    let at = at as f64 / f64::from(SAMPLE_RATE);
    c.stream.as_ref().is_ok_and(|s| s.token_times().last().is_some_and(|(_, t)| f64::from(*t) >= at))
}

/// The byte end in `full` of the text spelled by the tokens emitted before sample `at` (from the
/// stream's start); `None` when the tokens do not spell `full`.
fn text_before(tokens: &[(String, f32)], full: &str, at: u64) -> Option<usize> {
    if tokens.iter().map(|(t, _)| visible(t)).sum::<usize>() != visible(full) {
        return None;
    }
    let at = at as f64 / f64::from(SAMPLE_RATE);
    let k: usize = tokens.iter().take_while(|(_, t)| f64::from(*t) < at).map(|(t, _)| visible(t)).sum();
    if k == 0 {
        return Some(0);
    }
    let mut n = 0;
    for (i, ch) in full.char_indices() {
        if !ch.is_whitespace() && ch != '\u{2581}' {
            n += 1;
            if n == k {
                return Some(kiku_core::lang::cluster_end(full, i + ch.len_utf8()));
            }
        }
    }
    Some(full.len())
}

/// Sample index → time.
fn time_of(sample: u64) -> Duration {
    Duration::from_secs_f64(sample as f64 / f64::from(SAMPLE_RATE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{LocalVadOptions, LocalVadPipeline};
    use crate::speaker::tests::SignEmbedder;
    use crate::speaker::SpeakerConfig;
    use crate::VadFactory;
    use std::sync::atomic::AtomicUsize;

    /// Text: the distinct runs of sample values heard ("3 4"), and `|n` with the number of samples
    /// heard. The final appends `.`; value 9 fails the decode.
    struct FakeModel {
        hold: Arc<AtomicBool>,
        opened: Arc<AtomicUsize>,
    }

    impl FakeModel {
        fn new() -> Self {
            Self { hold: Arc::new(AtomicBool::new(false)), opened: Arc::new(AtomicUsize::new(0)) }
        }
    }

    struct FakeStream {
        hold: Arc<AtomicBool>,
        words: Vec<i16>,
        heard: usize,
    }

    impl FakeStream {
        fn text(&self) -> String {
            let words: Vec<String> = self.words.iter().map(i16::to_string).collect();
            format!("{}|{}", words.join(" "), self.heard)
        }
    }

    impl RecognizerStream for FakeStream {
        fn accept(&mut self, samples: &[f32]) -> Result<String, SpeechError> {
            while self.hold.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            for &s in samples {
                let v = (s * 32768.0).round() as i16;
                if v != 0 && self.words.last() != Some(&v) {
                    self.words.push(v);
                }
            }
            self.heard += samples.len();
            if self.words.contains(&9) {
                return Err(SpeechError::new("decode_failed", "nine"));
            }
            Ok(if self.words.is_empty() { String::new() } else { self.text() })
        }
        fn finish(&mut self) -> Result<String, SpeechError> {
            Ok(if self.words.is_empty() { String::new() } else { format!("{}.", self.text()) })
        }
    }

    impl OfflineTranscriber for FakeModel {
        fn transcribe(&self, _: &[f32]) -> Result<String, SpeechError> {
            unreachable!("a streaming model is captioned from streams")
        }
        fn is_streaming(&self) -> bool {
            true
        }
        fn open_stream(&self) -> Result<Box<dyn RecognizerStream>, SpeechError> {
            self.opened.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakeStream { hold: self.hold.clone(), words: Vec::new(), heard: 0 }))
        }
    }

    /// Non-zero samples are speech. A segment closes at the first zero (and is dropped when
    /// shorter than `min`). While speech goes on, a segment `cut` long is cut `back` samples
    /// before the newest sample (the splitter cuts at a pause it has already passed).
    struct TestVad {
        pos: u64,
        open: Option<(u64, Vec<f32>)>,
        ready: VecDeque<SpeechSegment>,
        min: usize,
        cut: usize,
        back: usize,
    }

    fn vad(min: usize, cut: usize, back: usize) -> VadFactory {
        Arc::new(move || Ok(Box::new(TestVad { pos: 0, open: None, ready: VecDeque::new(), min, cut, back }) as Box<dyn VoiceActivityDetector>))
    }

    fn at(sample: u64) -> Duration {
        Duration::from_secs_f64(sample as f64 / f64::from(SAMPLE_RATE))
    }

    impl TestVad {
        fn close(&mut self) {
            if let Some((start, samples)) = self.open.take()
                && samples.len() >= self.min
            {
                self.ready.push_back(SpeechSegment { start: at(start), samples });
            }
        }
    }

    impl VoiceActivityDetector for TestVad {
        fn accept(&mut self, samples: &[f32]) {
            for &s in samples {
                if s != 0.0 {
                    let pos = self.pos;
                    self.open.get_or_insert_with(|| (pos, Vec::new())).1.push(s);
                    if let Some((start, buf)) = self.open.as_mut()
                        && buf.len() >= self.cut
                    {
                        let keep = buf.len() - self.back;
                        let rest = buf.split_off(keep);
                        self.ready.push_back(SpeechSegment { start: at(*start), samples: std::mem::replace(buf, rest) });
                        *start += keep as u64;
                    }
                } else {
                    self.close();
                }
                self.pos += 1;
            }
        }
        fn flush(&mut self) {
            self.close();
        }
        fn pop(&mut self) -> Option<SpeechSegment> {
            self.ready.pop_front()
        }
        fn is_speech(&self) -> bool {
            self.open.is_some()
        }
    }

    fn pipeline(model: Arc<FakeModel>, vad: VadFactory) -> LocalVadPipeline {
        LocalVadPipeline::new(model, vad).with_options(LocalVadOptions::default())
    }

    /// Sends `value` for `n` samples in 0.1 s chunks.
    async fn send(tx: &mpsc::Sender<Result<Arc<[i16]>, String>>, value: i16, n: usize) {
        let mut left = n;
        while left > 0 {
            let k = left.min(1_600);
            tx.send(Ok(vec![value; k].into())).await.unwrap();
            left -= k;
        }
    }

    async fn run_to_end(session: crate::CaptionSession, rx: mpsc::UnboundedReceiver<CaptionEvent>) -> Vec<CaptionEvent> {
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        session.stop().await;
        collect(rx).await
    }

    async fn collect(mut rx: mpsc::UnboundedReceiver<CaptionEvent>) -> Vec<CaptionEvent> {
        let mut out = Vec::new();
        while let Some(e) = rx.recv().await {
            out.push(e);
        }
        out
    }

    fn finals(events: &[CaptionEvent]) -> Vec<(String, Duration, Duration, FinalizeReason)> {
        events
            .iter()
            .filter_map(|e| match e {
                CaptionEvent::Final { text, start, end, reason, .. } => Some((text.clone(), *start, *end, *reason)),
                _ => None,
            })
            .collect()
    }

    fn partials(events: &[CaptionEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                CaptionEvent::Partial { partial_text, .. } => Some(partial_text.clone()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn partials_grow_while_speaking_and_the_close_is_one_final() {
        let p = pipeline(Arc::new(FakeModel::new()), vad(1, usize::MAX, 0));
        let (tx, rx) = mpsc::channel(64);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja-JP", ev_tx).await.unwrap();
        send(&tx, 0, 16_000).await;
        send(&tx, 5, 16_000).await;
        send(&tx, 0, 1_600).await;
        drop(tx);
        let events = run_to_end(session, ev_rx).await;
        // The stream starts 0.5 s before the chunk where speech began and hears each chunk.
        let p = partials(&events);
        assert_eq!(p.first().map(String::as_str), Some("5|9600"), "{p:?}");
        assert_eq!(p.last().map(String::as_str), Some("5|24000"), "{p:?}");
        assert_eq!(p.len(), 10);
        assert_eq!(finals(&events), vec![("5|24000.".into(), at(16_000), at(32_000), FinalizeReason::Silence)]);
        assert!(events.iter().any(|e| matches!(e, CaptionEvent::Final { language, .. } if language == "ja")));
        assert!(matches!(events.last(), Some(CaptionEvent::State(CaptionPipelineState::Stopped))));
    }

    #[tokio::test]
    async fn a_cut_at_the_newest_audio_closes_the_stream_and_a_new_one_continues() {
        let model = Arc::new(FakeModel::new());
        let p = pipeline(model.clone(), vad(1, 16_000, 0));
        let (tx, rx) = mpsc::channel(64);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        send(&tx, 3, 16_000).await;
        send(&tx, 4, 8_000).await;
        send(&tx, 0, 1_600).await;
        drop(tx);
        let events = run_to_end(session, ev_rx).await;
        assert_eq!(
            finals(&events),
            vec![
                ("3|16000.".into(), at(0), at(16_000), FinalizeReason::Silence),
                // The new stream first hears 0.5 s of silence (CUT_LEAD).
                ("4|16000.".into(), at(16_000), at(24_000), FinalizeReason::Silence),
            ]
        );
        assert_eq!(model.opened.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_cut_in_audio_the_stream_already_heard_is_decoded_again_without_repeats() {
        // The cut falls 0.4 s back, inside what the stream has already been fed.
        let model = Arc::new(FakeModel::new());
        let p = pipeline(model.clone(), vad(1, 22_400, 6_400));
        let (tx, rx) = mpsc::channel(64);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        send(&tx, 3, 16_000).await;
        send(&tx, 4, 16_000).await;
        send(&tx, 0, 1_600).await;
        drop(tx);
        let events = run_to_end(session, ev_rx).await;
        assert_eq!(
            finals(&events),
            vec![
                ("3|16000.".into(), at(0), at(16_000), FinalizeReason::Silence),
                ("4|24000.".into(), at(16_000), at(32_000), FinalizeReason::Silence),
            ]
        );
        // The piece got its own stream; the continuing speech a new one.
        assert_eq!(model.opened.load(Ordering::SeqCst), 3);
        // No partial of the discarded stream shows text of the next piece twice.
        assert!(partials(&events).iter().all(|t| !t.starts_with("3 4") || !t.contains("|32000")));
    }

    #[tokio::test]
    async fn speech_shorter_than_the_vad_minimum_gives_no_final() {
        let p = pipeline(Arc::new(FakeModel::new()), vad(8_000, usize::MAX, 0));
        let (tx, rx) = mpsc::channel(64);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        send(&tx, 2, 3_200).await;
        send(&tx, 0, 16_000).await;
        send(&tx, 6, 16_000).await;
        send(&tx, 0, 1_600).await;
        drop(tx);
        let events = run_to_end(session, ev_rx).await;
        let f = finals(&events);
        assert_eq!(f.len(), 1, "{f:?}");
        // Only the long speech was heard by the stream that produced a final.
        assert!(f[0].0.starts_with("6|"), "{f:?}");
    }

    #[tokio::test]
    async fn stop_flushes_the_open_speech_and_labels_speakers() {
        let p = pipeline(Arc::new(FakeModel::new()), vad(1, usize::MAX, 0)).with_speakers(SpeakerConfig::new(Arc::new(SignEmbedder)));
        let (tx, rx) = mpsc::channel(64);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        send(&tx, 6, 16_000).await;
        send(&tx, 0, 16_000).await;
        send(&tx, -6, 16_000).await;
        session.stop().await;
        drop(tx);
        let events = collect(ev_rx).await;
        let got: Vec<(String, FinalizeReason, Option<String>)> = events
            .iter()
            .filter_map(|e| match e {
                CaptionEvent::Final { text, reason, speaker, .. } => Some((text.clone(), *reason, speaker.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!((got[0].1, got[0].2.as_deref()), (FinalizeReason::Silence, Some("S1")));
        assert_eq!((got[1].1, got[1].2.as_deref()), (FinalizeReason::FlushRequested, Some("S2")));
        assert!(got[1].0.starts_with("-6|"), "{got:?}");
    }

    #[tokio::test]
    async fn a_failed_stream_is_a_failed_segment_and_the_next_one_works() {
        let p = pipeline(Arc::new(FakeModel::new()), vad(1, usize::MAX, 0));
        let (tx, rx) = mpsc::channel(64);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        send(&tx, 9, 16_000).await;
        send(&tx, 0, 16_000).await;
        send(&tx, 1, 16_000).await;
        send(&tx, 0, 1_600).await;
        drop(tx);
        let metrics_and_events = {
            while !session.is_finished() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let m = session.metrics();
            session.stop().await;
            (m, collect(ev_rx).await)
        };
        let (metrics, events) = metrics_and_events;
        assert_eq!(events.iter().filter(|e| matches!(e, CaptionEvent::SegmentFailed { code, .. } if code == "decode_failed")).count(), 1);
        assert_eq!(finals(&events).len(), 1);
        assert_eq!((metrics.failed_segment_count, metrics.final_count), (1, 1));
    }

    #[tokio::test]
    async fn a_slow_decoder_never_holds_up_the_audio() {
        let model = Arc::new(FakeModel::new());
        model.hold.store(true, Ordering::SeqCst);
        let hold = model.hold.clone();
        let p = pipeline(model, vad(1, usize::MAX, 0));
        let (tx, rx) = mpsc::channel(4);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        // 5 s of speech through a 4-chunk channel: only possible if the worker keeps reading.
        tokio::time::timeout(Duration::from_secs(5), send(&tx, 7, 80_000)).await.expect("audio intake blocked");
        tokio::time::timeout(Duration::from_secs(5), async {
            while session.metrics().audio_received_seconds < 5.0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("all audio received while decoding is held");
        assert!(session.metrics().pending_audio_seconds > 4.0);
        hold.store(false, Ordering::SeqCst);
        send(&tx, 0, 1_600).await;
        drop(tx);
        let events = run_to_end(session, ev_rx).await;
        assert_eq!(finals(&events).first().map(|f| f.0.as_str()), Some("7|80000."));
    }

    #[tokio::test]
    async fn a_slow_speaker_embedder_never_holds_up_the_audio_and_finals_keep_order_and_labels() {
        use crate::speaker::tests::HeldEmbedder;
        let hold = Arc::new(AtomicBool::new(true));
        let p = pipeline(Arc::new(FakeModel::new()), vad(1, usize::MAX, 0)).with_speakers(SpeakerConfig::new(Arc::new(HeldEmbedder(hold.clone()))));
        let (tx, rx) = mpsc::channel(4);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        // Three utterances (S1, S2, S1): 9 s through a 4-chunk queue while no embedding finishes.
        tokio::time::timeout(Duration::from_secs(5), async {
            for v in [6, -6, 6] {
                send(&tx, v, 32_000).await;
                send(&tx, 0, 16_000).await;
            }
        })
        .await
        .expect("audio intake blocked by speaker labelling");
        tokio::time::timeout(Duration::from_secs(5), async {
            while session.metrics().audio_received_seconds < 9.0 || session.metrics().pending_audio_seconds > 0.0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("all audio received and decoded while labelling is held");
        // Decoded, but no final goes out before its label.
        let mut early = Vec::new();
        while let Ok(e) = ev_rx.try_recv() {
            early.push(e);
        }
        assert!(finals(&early).is_empty(), "{:?}", finals(&early));
        assert!(session.metrics().max_audio_stall_ms < 1_000, "{:?}", session.metrics());
        hold.store(false, Ordering::SeqCst);
        drop(tx);
        let mut events = early;
        events.extend(run_to_end(session, ev_rx).await);
        let got: Vec<(String, Option<String>)> = events
            .iter()
            .filter_map(|e| match e {
                CaptionEvent::Final { text, speaker, .. } => Some((text.clone(), speaker.clone())),
                _ => None,
            })
            .collect();
        let texts: Vec<&str> = got.iter().map(|g| g.0.as_str()).collect();
        // The first stream has no audio before it for the preroll.
        assert_eq!(texts, ["6|32000.", "-6|40000.", "6|40000."], "{got:?}");
        let speakers: Vec<Option<&str>> = got.iter().map(|g| g.1.as_deref()).collect();
        assert_eq!(speakers, [Some("S1"), Some("S2"), Some("S1")]);
        // Times keep their order too.
        let f = finals(&events);
        assert!(f.windows(2).all(|w| w[0].2 <= w[1].1), "{f:?}");
        assert!(matches!(events.last(), Some(CaptionEvent::State(CaptionPipelineState::Stopped))));
    }

    #[tokio::test]
    async fn a_pause_after_five_seconds_commits_the_text_before_it_and_the_stream_goes_on() {
        use crate::pause::tests::EnergyVad;
        use crate::pause::{PauseCommits, PauseOptions};
        const KANA: &str = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわをん";
        let main: VadFactory = Arc::new(|| Ok(Box::new(EnergyVad::new(500)) as Box<dyn VoiceActivityDetector>));
        let detector: VadFactory = Arc::new(|| Ok(Box::new(EnergyVad::new(100)) as Box<dyn VoiceActivityDetector>));
        let pauses = PauseCommits { detector, options: PauseOptions::default(), enabled: Arc::new(AtomicBool::new(true)) };
        let p = LocalVadPipeline::new(Arc::new(ScriptModel(KANA)), main).with_pauses(pauses);
        let (tx, rx) = mpsc::channel(256);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        // 6 s, a 400 ms pause (shorter than the VAD's 500 ms silence), 3 s, silence.
        send(&tx, 3000, 96_000).await;
        send(&tx, 0, 6_400).await;
        send(&tx, 3000, 48_000).await;
        send(&tx, 0, 16_000).await;
        drop(tx);
        while !session.is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let metrics = session.metrics();
        session.stop().await;
        let events = collect(ev_rx).await;
        let f = finals(&events);
        let texts: Vec<&str> = f.iter().map(|x| x.0.as_str()).collect();
        // One character per 0.2 s: the 32 emitted before the pause was reported (6.3 s) are
        // committed; the stream goes on and its final is the rest.
        assert_eq!(texts.len(), 2, "{f:?}");
        assert_eq!(texts[0].chars().count(), 32, "{f:?}");
        assert_eq!(texts.concat(), KANA, "nothing repeated or lost");
        assert_eq!((f[0].3, f[1].3), (FinalizeReason::Silence, FinalizeReason::Silence));
        // The commit ends where the pause began; the rest runs to the end of the segment.
        assert!((f[0].2.as_secs_f64() - 6.0).abs() < 0.05, "{f:?}");
        assert_eq!(f[1].1, f[0].2);
        assert_eq!(f[1].2, at(150_400));
        // The commit came while the speech after the pause was still being heard.
        let first_final = events.iter().position(|e| matches!(e, CaptionEvent::Final { .. })).unwrap();
        assert!(partials(&events[first_final..]).len() > 3, "{:?}", partials(&events));
        // One segment, finalized once; nothing is left outstanding.
        assert!((metrics.audio_finalized_seconds - 9.4).abs() < 0.06, "{metrics:?}");
        assert_eq!(metrics.pending_audio_seconds, 0.0);
    }

    #[tokio::test]
    async fn pauses_are_not_committed_while_switched_off() {
        use crate::pause::tests::EnergyVad;
        use crate::pause::{PauseCommits, PauseOptions};
        let main: VadFactory = Arc::new(|| Ok(Box::new(EnergyVad::new(500)) as Box<dyn VoiceActivityDetector>));
        let detector: VadFactory = Arc::new(|| Ok(Box::new(EnergyVad::new(100)) as Box<dyn VoiceActivityDetector>));
        let pauses = PauseCommits { detector, options: PauseOptions::default(), enabled: Arc::new(AtomicBool::new(false)) };
        let p = LocalVadPipeline::new(Arc::new(ScriptModel("あいうえおかきくけこさしすせそたちつてとなにぬねの")), main).with_pauses(pauses);
        let (tx, rx) = mpsc::channel(256);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        send(&tx, 3000, 96_000).await;
        send(&tx, 0, 6_400).await;
        send(&tx, 3000, 48_000).await;
        send(&tx, 0, 16_000).await;
        drop(tx);
        let events = run_to_end(session, ev_rx).await;
        assert_eq!(finals(&events).len(), 1);
    }

    /// Reads one character of a script per 0.2 s heard; every character is a token emitted at
    /// its time.
    struct ScriptModel(&'static str);

    struct ScriptStream {
        script: Vec<char>,
        heard: usize,
    }

    impl ScriptStream {
        fn chars(&self) -> usize {
            (self.heard / 3_200).min(self.script.len())
        }
    }

    impl RecognizerStream for ScriptStream {
        fn accept(&mut self, samples: &[f32]) -> Result<String, SpeechError> {
            self.heard += samples.len();
            Ok(self.script[..self.chars()].iter().collect())
        }
        fn finish(&mut self) -> Result<String, SpeechError> {
            Ok(self.script[..self.chars()].iter().collect())
        }
        fn token_times(&self) -> Vec<(String, f32)> {
            (0..self.chars()).map(|i| (self.script[i].to_string(), i as f32 * 0.2)).collect()
        }
    }

    impl OfflineTranscriber for ScriptModel {
        fn transcribe(&self, _: &[f32]) -> Result<String, SpeechError> {
            unreachable!()
        }
        fn is_streaming(&self) -> bool {
            true
        }
        fn open_stream(&self) -> Result<Box<dyn RecognizerStream>, SpeechError> {
            Ok(Box::new(ScriptStream { script: self.0.chars().collect(), heard: 0 }))
        }
    }

    #[tokio::test]
    async fn sentence_ends_are_committed_while_the_stream_runs_and_the_rest_is_the_final() {
        const SCRIPT: &str = "今日はいい天気ですね。明日は雨が降るでしょう。そして晴れ";
        let p = LocalVadPipeline::new(Arc::new(ScriptModel(SCRIPT)), vad(1, usize::MAX, 0)).with_options(LocalVadOptions::default());
        let (tx, rx) = mpsc::channel(256);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let session = p.start(rx, "ja", ev_tx).await.unwrap();
        send(&tx, 0, 16_000).await;
        send(&tx, 5, 96_000).await;
        send(&tx, 0, 1_600).await;
        drop(tx);
        let events = run_to_end(session, ev_rx).await;
        let f = finals(&events);
        let texts: Vec<&str> = f.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(texts, ["今日はいい天気ですね。", "明日は雨が降るでしょう。", "そして晴れ"], "{f:?}");
        assert_eq!(texts.concat(), SCRIPT, "nothing repeated or lost");
        let reasons: Vec<FinalizeReason> = f.iter().map(|x| x.3).collect();
        assert_eq!(reasons, [FinalizeReason::PunctuationStable, FinalizeReason::PunctuationStable, FinalizeReason::Silence]);
        // The stream starts 0.5 s before the speech (at 0.5 s); "。" is the token at 2.0 s, the
        // next at 2.2 s: the first sentence ends between them.
        let secs = |d: Duration| d.as_secs_f64();
        assert!((secs(f[0].2) - 2.6).abs() < 0.01, "{f:?}");
        assert_eq!(f[1].1, f[0].2);
        assert!((secs(f[1].2) - 5.0).abs() < 0.01, "{f:?}");
        assert_eq!((f[2].1, f[2].2), (f[1].2, at(112_000)));
        // Once committed, a sentence is no longer in the partial line.
        let after_first = events.iter().position(|e| matches!(e, CaptionEvent::Final { .. })).unwrap();
        assert!(partials(&events[after_first..]).iter().all(|t| !t.contains("天気")), "{:?}", partials(&events));
        assert!(partials(&events).iter().any(|t| t.starts_with("明日は")));
    }

    #[test]
    fn only_a_stable_sentence_end_with_text_after_it_is_committed() {
        // Not in the previous chunk's text yet.
        assert_eq!(commit_point("今日はいい天気", "今日はいい天気ですね。明日"), None);
        // Nothing after it yet.
        assert_eq!(commit_point("今日はいい天気ですね。", "今日はいい天気ですね。"), None);
        assert_eq!(commit_point("今日はいい天気ですね。明", "今日はいい天気ですね。明日"), Some("今日はいい天気ですね。".len()));
        // Too short alone: joined with the next sentence.
        assert_eq!(commit_point("はい。そうですね。次の", "はい。そうですね。次の話"), Some("はい。そうですね。".len()));
        // Closing quotes stay with the sentence; the last eligible end wins.
        let t = "彼は「本当ですか？」と聞いた。それで終わり";
        assert_eq!(commit_point(t, t), Some("彼は「本当ですか？」と聞いた。".len()));
        // An ellipsis is not a sentence end.
        assert_eq!(commit_point("それは……まあいい", "それは……まあいい"), None);
    }

    #[test]
    fn a_commit_spans_its_tokens_or_falls_back_to_proportion() {
        let tokens: Vec<(String, f32)> = "ab。cd".chars().enumerate().map(|(i, c)| (c.to_string(), i as f32)).collect();
        // "ab。" ends between "。" (2 s) and "c" (3 s); starts 0.3 s before "a" (clamped to 0).
        assert_eq!(commit_span(&tokens, "ab。cd", 0, "ab。".len(), 80_000), (0, 40_000));
        // Tokens that do not spell the text: in proportion to the characters.
        assert_eq!(commit_span(&tokens[..2], "ab。cd", 0, "ab。".len(), 80_000), (0, 48_000));
    }

}
