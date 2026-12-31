//! The screen recorder: FFmpeg process lifecycle, the audio pump (meeting mix or own loopback),
//! the clock-driven audio output loop, graceful stop and result validation.
//!
//! `start` and `stop` block (pipe connect up to 10 s, FFmpeg shutdown up to ~20 s); call them from
//! a blocking context (e.g. `tokio::task::spawn_blocking`).

use crate::failure::{sanitized_stderr_for_log, FailureReason, StderrTail};
use crate::job::JobObject;
use crate::pipe::{PipeServer, PipeWriteError, PipeWriter};
use crate::mp4;
use crate::timeline::{to_le_bytes, AudioTimeline, AudioTimelineMetrics};
use crate::{args, process, windows, CaptureTargetType, RecordingError, RecordingOptions, RecordingResult};
use kiku_audio::capture::{Capture, Source};
use kiku_audio::mixer::Chunk;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const STALL: Duration = Duration::from_secs(3);
const MAX_CLOCK_ERROR_MS: f64 = 2000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderState {
    Recording,
    Stopped,
}

/// Where the recording's audio comes from.
pub enum RecordingAudio {
    /// The session mixer's recording branch (system + microphone), so exactly one loopback exists
    /// and the recording hears the same mix as the live captions.
    Mixed(tokio::sync::mpsc::Receiver<Chunk>),
    /// Open a system loopback just for the recording.
    OwnLoopback,
}

enum Pump {
    Thread(JoinHandle<()>),
    Capture(Capture),
}

pub struct ScreenRecorder {
    options: RecordingOptions,
    child: Option<Child>,
    job: Option<JobObject>,
    stderr_thread: Option<JoinHandle<()>>,
    stderr_tail: StderrTail,
    timeline: Option<Arc<AudioTimeline>>,
    clock: Instant,
    stop_flag: Arc<AtomicBool>,
    audio_faulted: Arc<AtomicBool>,
    pump: Option<Pump>,
    output: Option<JoinHandle<Option<PipeWriter>>>,
    result: Option<RecordingResult>,
}

impl ScreenRecorder {
    pub fn start(options: RecordingOptions, audio: RecordingAudio) -> Result<Self, RecordingError> {
        if !options.ffmpeg_path.is_file() {
            return Err(RecordingError::new("ffmpeg_missing", format!("未找到 FFmpeg：{}", options.ffmpeg_path.display())));
        }
        if options.capture_type == CaptureTargetType::Window
            && !options.target_title.as_deref().is_some_and(windows::window_exists)
        {
            return Err(RecordingError::new("target_missing", "目标窗口不存在或已关闭。"));
        }
        if let Some(dir) = std::path::absolute(&options.output_path).ok().as_deref().and_then(|p| p.parent()) {
            std::fs::create_dir_all(dir)
                .map_err(|e| RecordingError::new("output_dir_failed", format!("无法创建录制输出目录：{e}")))?;
        }

        let mut rec = Self {
            options,
            child: None,
            job: None,
            stderr_thread: None,
            stderr_tail: StderrTail::new(),
            timeline: None,
            clock: Instant::now(),
            stop_flag: Arc::new(AtomicBool::new(false)),
            audio_faulted: Arc::new(AtomicBool::new(false)),
            pump: None,
            output: None,
            result: None,
        };
        match rec.start_inner(audio) {
            Ok(()) => {
                tracing::info!(encoder = %rec.options.encoder, target = ?rec.options.capture_type, "recording started");
                Ok(rec)
            }
            Err(e) => {
                rec.abort();
                Err(e)
            }
        }
    }

    fn start_inner(&mut self, audio: RecordingAudio) -> Result<(), RecordingError> {
        let mut server = None;
        if self.options.include_system_audio {
            let s = PipeServer::create()?;
            let timeline = Arc::new(AudioTimeline::new(20, Duration::from_secs(1)));
            // Warm audio capture up BEFORE FFmpeg so its cold start is over by the recording epoch.
            self.pump = Some(start_pump(audio, timeline.clone(), self.stop_flag.clone())?);
            self.timeline = Some(timeline);
            server = Some(s);
        }

        let argv = args::build(&self.options, server.as_ref().map(PipeServer::name))?;
        let mut child = process::hidden(&self.options.ffmpeg_path)
            .args(&argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| RecordingError::new("ffmpeg_start_failed", format!("无法启动 FFmpeg 进程：{e}")))?;
        match JobObject::kill_on_close().and_then(|j| j.assign(&child).map(|_| j)) {
            Ok(j) => self.job = Some(j),
            Err(e) => tracing::warn!(error = %e, "Job Object unavailable; relying on explicit kill"),
        }
        if let Some(err) = child.stderr.take() {
            let tail = self.stderr_tail.clone();
            self.stderr_thread = Some(std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    tracing::debug!(target: "ffmpeg", "{line}");
                    tail.push(line);
                }
            }));
        }
        self.child = Some(child);

        if let (Some(server), Some(timeline)) = (server, self.timeline.clone()) {
            // Recording epoch = FFmpeg launch (≈ first video frame). Drop the warm-up backlog; audio
            // captured while FFmpeg initializes is back-filled once the pipe connects.
            timeline.reset();
            self.clock = Instant::now();
            let child = self.child.as_mut().expect("child");
            let writer = server.wait_for_connection(Duration::from_secs(10), || matches!(child.try_wait(), Ok(Some(_))))?;
            let (stop, faulted, clock) = (self.stop_flag.clone(), self.audio_faulted.clone(), self.clock);
            self.output = Some(
                std::thread::Builder::new()
                    .name("kiku-rec-audio".into())
                    .spawn(move || output_loop(writer, timeline, clock, stop, faulted))
                    .expect("spawn output loop"),
            );
        }
        Ok(())
    }

    pub fn state(&self) -> RecorderState {
        if self.result.is_some() { RecorderState::Stopped } else { RecorderState::Recording }
    }

    /// True while FFmpeg is still running.
    pub fn is_running(&mut self) -> bool {
        self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    /// True while the picture is still being recorded. FFmpeg outlives a lost picture as long as
    /// audio arrives, so [`is_running`](Self::is_running) alone is not enough.
    pub fn is_capturing(&mut self) -> bool {
        self.stderr_tail.capture_lost().is_none() && self.is_running()
    }

    /// True after [`stop`] has begun, so a watchdog can ignore the normal shutdown.
    pub fn stop_requested(&self) -> bool {
        self.stop_flag.load(Ordering::SeqCst) || self.result.is_some()
    }

    /// How long this recording has been running (from the FFmpeg launch / audio epoch).
    pub fn elapsed(&self) -> Duration {
        self.clock.elapsed()
    }

    /// Last FFmpeg stderr lines kept for classification. Window titles are not stripped here;
    /// callers that log must use [`crate::failure::sanitized_stderr_for_log`].
    pub fn stderr_lines(&self) -> Vec<String> {
        self.stderr_tail.lines()
    }

    pub fn failure_reason(&self) -> FailureReason {
        self.stderr_tail.classify()
    }

    pub fn audio_metrics(&self) -> Option<AudioTimelineMetrics> {
        self.timeline.as_ref().map(|t| t.metrics(self.clock.elapsed()))
    }

    /// Stops gracefully: end the audio (tail padded to the session end, EOF so FFmpeg drains it),
    /// then 'q' to FFmpeg, kill after 15 s, then check the MP4's structure.
    pub fn stop(mut self) -> RecordingResult {
        self.stop_inner()
    }

    fn stop_inner(&mut self) -> RecordingResult {
        if let Some(r) = &self.result {
            return r.clone();
        }
        let end = self.clock.elapsed();
        self.stop_flag.store(true, Ordering::SeqCst);
        stop_pump(self.pump.take());
        let writer = self.output.take().and_then(|t| t.join().ok().flatten());
        if let Some(writer) = writer {
            if let Some(t) = self.timeline.as_ref().filter(|_| !self.audio_faulted.load(Ordering::SeqCst)) {
                let tail = t.flush(end);
                if !tail.is_empty() && writer.send(to_le_bytes(&tail), STALL).is_err() {
                    tracing::warn!("could not write the final audio tail");
                }
            }
            writer.close(STALL);
            std::thread::sleep(Duration::from_millis(300)); // let FFmpeg read the drained tail
        }

        if let Some(child) = self.child.as_mut() {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(b"q");
                let _ = stdin.flush();
            }
            if !process::wait_timeout(child, Duration::from_secs(15)) {
                let _ = child.kill();
                process::wait_timeout(child, Duration::from_secs(5));
            }
        }
        if let Some(t) = self.stderr_thread.take() {
            let _ = t.join();
        }
        let result = self.build_result();
        self.job = None;
        if result.is_complete {
            tracing::info!(complete = result.is_complete, exit = ?result.exit_code, bytes = result.file_size_bytes, "recording stopped");
        } else {
            let reason = result.failure_reason.unwrap_or(FailureReason::Unknown);
            tracing::warn!(
                complete = result.is_complete,
                playable = result.is_playable,
                exit = ?result.exit_code,
                bytes = result.file_size_bytes,
                reason = reason.as_str(),
                stderr = %sanitized_stderr_for_log(&self.stderr_tail.lines()),
                "recording stopped"
            );
        }
        self.result = Some(result.clone());
        result
    }

    fn build_result(&mut self) -> RecordingResult {
        let o = &self.options;
        let exit_code = self.child.as_mut().and_then(|c| c.try_wait().ok().flatten()).and_then(|s| s.code());
        let size = std::fs::metadata(&o.output_path).map(|m| m.len()).unwrap_or(0);
        let info = if size > 0 { mp4::inspect(&o.output_path) } else { None };
        let playable = info.as_ref().is_some_and(mp4::Mp4Info::is_playable);
        let exit_ok = matches!(exit_code, Some(0) | Some(255)); // 'q' / SIGINT-style clean stops
        let (is_complete, message) = if size == 0 {
            (false, "输出为 0 字节，录制失败。")
        } else {
            let complete = exit_ok && playable && self.stderr_tail.capture_lost().is_none();
            let msg = if complete {
                "录制完成，MP4 可播放。"
            } else if info.is_none() {
                "无法读取 MP4 进行校验，标记为可能不完整。"
            } else if playable {
                "MP4 可播放，但录制没有正常结束，标记为不完整。"
            } else {
                "MP4 校验未通过（可能不可播放或缺少视频流）。"
            };
            (complete, msg)
        };
        let failure_reason = if is_complete { None } else { Some(self.stderr_tail.classify()) };
        RecordingResult {
            output_path: o.output_path.clone(),
            is_complete,
            encoder: o.encoder.clone(),
            exit_code,
            file_size_bytes: size,
            video_duration: info.as_ref().and_then(|p| p.video_duration),
            audio_duration: info.as_ref().and_then(|p| p.audio_duration),
            message: message.into(),
            is_playable: playable,
            failure_reason,
        }
    }

    /// Failed start: tear everything down without validating.
    fn abort(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        stop_pump(self.pump.take());
        if let Some(t) = self.output.take() {
            let _ = t.join();
        }
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(t) = self.stderr_thread.take() {
            let _ = t.join();
        }
        self.job = None;
        self.result = Some(RecordingResult {
            output_path: self.options.output_path.clone(),
            is_complete: false,
            encoder: self.options.encoder.clone(),
            exit_code: None,
            file_size_bytes: 0,
            video_duration: None,
            audio_duration: None,
            message: "录制启动失败。".into(),
            is_playable: false,
            failure_reason: Some(self.stderr_tail.classify()),
        });
    }
}

impl Drop for ScreenRecorder {
    fn drop(&mut self) {
        if self.result.is_none() {
            self.stop_inner();
        }
    }
}

fn start_pump(audio: RecordingAudio, timeline: Arc<AudioTimeline>, stop: Arc<AtomicBool>) -> Result<Pump, RecordingError> {
    match audio {
        RecordingAudio::OwnLoopback => Capture::start(Source::System, move |pcm| timeline.append(pcm))
            .map(Pump::Capture)
            .map_err(|e| RecordingError::new("audio_start_failed", format!("无法打开系统声音：{e}"))),
        RecordingAudio::Mixed(mut rx) => Ok(Pump::Thread(
            std::thread::Builder::new()
                .name("kiku-rec-pump".into())
                .spawn(move || {
                    use tokio::sync::mpsc::error::TryRecvError;
                    while !stop.load(Ordering::SeqCst) {
                        match rx.try_recv() {
                            Ok(Ok(pcm)) => timeline.append(&pcm),
                            Ok(Err(e)) => {
                                tracing::warn!(error = %e, "recording audio source faulted");
                                break;
                            }
                            Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
                            Err(TryRecvError::Disconnected) => break,
                        }
                    }
                })
                .expect("spawn audio pump"),
        )),
    }
}

fn stop_pump(pump: Option<Pump>) {
    match pump {
        Some(Pump::Thread(t)) => {
            let _ = t.join();
        }
        Some(Pump::Capture(c)) => {
            let _ = c.stop();
        }
        None => {}
    }
}

/// Writes exactly the PCM due per the monotonic clock. Returns the writer for the stop sequence,
/// or None once the audio path faulted (stall, broken pipe, clock error).
fn output_loop(
    writer: PipeWriter,
    timeline: Arc<AudioTimeline>,
    clock: Instant,
    stop: Arc<AtomicBool>,
    faulted: Arc<AtomicBool>,
) -> Option<PipeWriter> {
    while !stop.load(Ordering::SeqCst) {
        let pcm = timeline.produce_up_to(clock.elapsed());
        if !pcm.is_empty() {
            match writer.send(to_le_bytes(&pcm), STALL) {
                Ok(()) => {}
                Err(PipeWriteError::Stalled) => {
                    tracing::warn!("audio pipe write stalled (FFmpeg not consuming); stopping recording audio");
                    faulted.store(true, Ordering::SeqCst);
                    return None;
                }
                Err(PipeWriteError::Broken) => {
                    tracing::warn!("audio pipe broke (FFmpeg gone)");
                    faulted.store(true, Ordering::SeqCst);
                    return None;
                }
            }
        }
        if timeline.metrics(clock.elapsed()).clock_error_ms > MAX_CLOCK_ERROR_MS {
            tracing::warn!("audio timeline fell behind real time (>2 s); stopping recording audio");
            faulted.store(true, Ordering::SeqCst);
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Some(writer)
}
