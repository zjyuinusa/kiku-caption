//! One meeting: preflight, then audio, captions, optional recording and storage. Stop is idempotent.

use crate::state::AppState;
use crate::views::{CaptionView, MeetingView};
use kiku_audio::devices::default_output;
use kiku_audio::mixer::{Consumer, ConsumerHealth, MixOptions, SessionMixer};
use kiku_components::{SILERO_VAD, SPEAKER_CAMPPLUS};
use kiku_core::StoredSession;
use kiku_core::session::{
    PreflightInputs, PreflightReport, SessionCapabilities, evaluate_preflight,
};
use kiku_core::time::now_local;
use kiku_core::{
    MeetingSession, SessionTranslationOptions, TranscriptSegment, TranscriptStatus, id_n,
};
use kiku_recording::{CaptureTargetType, FailureReason, RecordingAudio, RecordingOptions, ScreenRecorder};
use kiku_speech::CaptionEvent;
use kiku_storage::build_session_directory;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use uuid::Uuid;

pub struct Live {
    mixer: Option<SessionMixer>,
    captions: Option<kiku_speech::RunningCaptions>,
    recorder: Option<ScreenRecorder>,
    events: Option<JoinHandle<()>>,
    pub session_id: Uuid,
    /// When audio capture began: caption times are relative to it.
    pub started_at: std::time::Instant,
    /// Read by the caption task for every final line; the home-page toggle flips it live.
    pub translate: Arc<AtomicBool>,
    /// Keeps the meeting's models leased until stop finishes.
    _speech: Option<crate::state::SpeechGuard>,
    /// Recognition language of this meeting (the language the other side is speaking).
    pub language: String,
    /// Present only when this meeting may remember voices. Stop waits for it after captions end.
    voice_task: Option<JoinHandle<()>>,
    /// Shared with [`AppState::voices`] so a rename during or just after the meeting can enroll.
    voices: Option<Arc<crate::voice_memory::MeetingVoices>>,
    /// Recording was requested for this meeting (even if FFmpeg later died).
    recording_wanted: bool,
    recording_path: Option<PathBuf>,
    /// One lasting notice per failure.
    recording_alerted: Arc<AtomicBool>,
    recording_from_ms: Arc<std::sync::Mutex<Option<u64>>>,
    recording_reason: Arc<std::sync::Mutex<FailureReason>>,
}

/// Per-meeting choices from the start dialog; persisted so the next meeting starts the same way.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartOptions {
    /// Ignored: Home 「自动（API）」 is always automatic. Kept so the start dialog can still send it.
    #[allow(dead_code)]
    pub recognition_language: Option<String>,
    /// Local caption language, one of [`kiku_core::LOCAL_LANGUAGES`].
    pub local_recognition_language: Option<String>,
    pub translation_enabled: Option<bool>,
    pub capture_type: Option<String>,
    pub capture_target: Option<String>,
    pub record_system_audio: Option<bool>,
    pub record_microphone: Option<bool>,
    pub microphone_device_id: Option<String>,
    /// `single` (one presenter) or `group` (discussion); the minutes use it.
    pub meeting_type: Option<String>,
    /// 会前资料: the ticked terms of this meeting. Deliberately NOT persisted to the settings: they
    /// are temporary and belong to this meeting's folder only.
    pub materials: Option<Vec<crate::materials::MaterialInput>>,
}

impl StartOptions {
    fn apply(&self, s: &mut kiku_config::UserSettings) {
        // Home 「自动（API）」 is always automatic. A start option cannot restore an older ja / en / zh.
        s.recognition_language = "auto".into();
        if let Some(v) = self
            .local_recognition_language
            .as_ref()
            .filter(|v| !v.trim().is_empty())
        {
            // An unknown code is kept, so preflight refuses it.
            s.local_recognition_language = kiku_core::stored_local_language(v);
        }
        if let Some(v) = self.translation_enabled {
            s.translation_enabled = v;
        }
        if let Some(v) = self.capture_type.as_ref().filter(|v| !v.trim().is_empty()) {
            s.capture_type = v.clone();
        }
        if self.capture_type.is_some() {
            s.capture_target = self.capture_target.clone().filter(|v| !v.trim().is_empty());
        }
        if let Some(v) = self.record_system_audio {
            s.record_system_audio = v;
        }
        if let Some(v) = self.record_microphone {
            s.record_microphone = v;
        }
        if let Some(v) = self.meeting_type.as_ref().filter(|v| !v.trim().is_empty()) {
            s.meeting_type = kiku_storage::meta::normalize_meeting_type(v);
        }
        if self.record_microphone.is_some() {
            s.microphone_device_id = self
                .microphone_device_id
                .clone()
                .filter(|v| !v.trim().is_empty());
        }
    }
}

pub async fn start(
    state: &AppState,
    app: &AppHandle,
    options: Option<StartOptions>,
) -> Result<PreflightReport, String> {
    if !state.machine.can_start() {
        return Err("已有会议在进行。".into());
    }
    let material_items = options.as_ref().and_then(|o| o.materials.clone()).unwrap_or_default();
    if let Some(options) = options {
        let mut settings = state.settings();
        options.apply(&mut settings);
        state.store_settings(settings)?;
    }
    state.machine.begin_preflight();
    publish_session(state, app);
    let settings = state.settings();
    let report = preflight(state, &settings);
    if report.has_blocking() {
        state.machine.try_transition(kiku_core::SessionState::Idle);
        publish_session(state, app);
        let _ = app.emit("preflight", &report);
        return Ok(report);
    }
    let recording = report.recording_available;
    let speech = settings.enable_speech_recognition;
    let caps = SessionCapabilities::compute(recording, speech, report.translation_available)
        .with_speaker_labels(report.speaker_labels_available);
    if caps.produces_nothing() {
        state.machine.try_transition(kiku_core::SessionState::Idle);
        publish_session(state, app);
        return Err("当前设置既不录制也不识别语音，无法开始会议。".into());
    }
    if !state
        .machine
        .try_transition(kiku_core::SessionState::Starting)
    {
        publish_session(state, app);
        return Err("无法进入启动状态。".into());
    }
    publish_session(state, app);

    let session_id = Uuid::new_v4();
    let language = kiku_core::effective_recognition_language(
        settings.caption_mode,
        &settings.api_asr_language(),
        &settings.local_recognition_language,
    );
    let target = kiku_core::ui_target_language(&settings.ui_language).to_string();
    let mut session = MeetingSession {
        id: session_id,
        started_at: now_local(),
        ended_at: None,
        recognition_language: language.clone(),
        output_directory: String::new(),
        recording_path: None,
        translation_enabled: Some(caps.translation_enabled),
        translation_source: Some(language.clone()),
        translation_target: Some(target),
        translation_model: Some(if settings.uses_local_translation() {
            settings.local_translation_model().to_string()
        } else {
            state.api.read().unwrap_or_else(|p| p.into_inner()).model.clone()
        }),
    };
    let root = state.storage_options.resolve_output_root();
    let directory = build_session_directory(&root, &session).map_err(|e| e.to_string())?;
    session.output_directory = directory.display().to_string();
    let recording_path = recording.then(|| directory.join("meeting.mp4"));
    session.recording_path = recording_path.as_ref().map(|p| p.display().to_string());
    if let Err(e) = state.storage.start_session(&session, |_| {}) {
        state
            .machine
            .try_transition(kiku_core::SessionState::Faulted);
        state.machine.try_transition(kiku_core::SessionState::Idle);
        publish_session(state, app);
        return Err(e.to_string());
    }
    if let Err(e) = kiku_storage::meta::save_meeting_type(&directory, &settings.meeting_type) {
        tracing::warn!(error = %e, "meeting type was not saved");
    }
    // 会前资料: the ticked terms become this meeting's temporary dictionary. Items marked
    // 「同时存入词典」 also go into the user's dictionary (and stay there).
    let meeting_terms = crate::materials::prepare(state, &material_items, &language);
    if !meeting_terms.is_empty()
        && let Err(e) = kiku_storage::materials::save_terms(&directory, &meeting_terms)
    {
        tracing::warn!(error = %e, "meeting terms were not saved");
    }

    let brought_up = bring_up(
        state,
        app,
        settings,
        caps,
        &language,
        session_id,
        &directory,
        recording_path.clone(),
        &meeting_terms,
    )
    .await;
    match brought_up {
        Ok(live) => {
            if let Some(voices) = live.voices.clone() {
                *state.voices.lock().unwrap_or_else(|p| p.into_inner()) = Some(voices);
            }
            let watch_recording = live.recording_wanted;
            *state.live.lock().unwrap_or_else(|p| p.into_inner()) = Some(live);
            state
                .machine
                .try_transition(kiku_core::SessionState::Running);
            let stored = StoredSession {
                session,
                state: "Running".into(),
                segment_count: 0,
            };
            let _ = app.emit("meeting", MeetingView::from_stored(&stored, true));
            publish_session(state, app);
            if caps.speech_recognition_enabled {
                crate::minutes::start_rolling(app, session_id);
                spawn_health(app.clone(), session_id);
            }
            if recording_watch_needed(watch_recording) {
                spawn_recording_watch(app.clone(), session_id);
            }
            Ok(report)
        }
        Err(error) => {
            state.storage.stop_session(now_local());
            state
                .machine
                .try_transition(kiku_core::SessionState::Faulted);
            state.machine.try_transition(kiku_core::SessionState::Idle);
            publish_session(state, app);
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn bring_up(
    state: &AppState,
    app: &AppHandle,
    // The settings preflight checked: a later save must not change this meeting's engine.
    settings: kiku_config::UserSettings,
    caps: SessionCapabilities,
    language: &str,
    session_id: Uuid,
    directory: &std::path::Path,
    recording_path: Option<PathBuf>,
    meeting_terms: &[kiku_core::materials::MeetingTerm],
) -> Result<Live, String> {
    let mut mixer = None;
    let mut captions = None;
    let mut recorder = None;
    let recording_wanted = recording_path.is_some();
    let recording_alerted = Arc::new(AtomicBool::new(false));
    let recording_from_ms = Arc::new(std::sync::Mutex::new(None));
    let recording_reason = Arc::new(std::sync::Mutex::new(FailureReason::Unknown));
    let mut events = None;
    let mut speech_guard = None;
    let mut voice_task = None;
    let mut kept_voices = None;
    let translate = Arc::new(AtomicBool::new(caps.translation_enabled));
    let started_at = std::time::Instant::now();

    if caps.speech_recognition_enabled {
        let guard = state.meeting_guard(&settings)?;
        let meeting_type = kiku_storage::meta::load_meeting_type(directory);
        let voices = Arc::new(crate::voice_memory::MeetingVoices::open(
            session_id,
            directory.to_path_buf(),
            settings.remember_speaker_voices,
            settings.speaker_labels && caps.speaker_labels_enabled,
            &meeting_type,
            kiku_config::VoiceprintStore::new(kiku_config::VoiceprintStore::default_path()),
        ));
        let (notify, voice_rx) = match voices.listener() {
            Some((notify, rx)) => (Some(notify), Some(rx)),
            None => (None, None),
        };
        let engine = state.caption_engine_with(&guard, meeting_terms, notify).await?;
        speech_guard = Some(guard);
        // The model is loaded before capture starts: audio that arrives while it loads (seconds
        // on a slow CPU) would otherwise wait in, and overflow, the speech queue.
        let engine = engine.prepared(language).await.map_err(|e| e.to_string())?;
        let consumers: &[Consumer] = if caps.recording_enabled {
            &[Consumer::SPEECH, Consumer::RECORDING]
        } else {
            &[Consumer::SPEECH]
        };
        let options = MixOptions {
            record_system_audio: settings.record_system_audio,
            record_microphone: settings.record_microphone,
            microphone_device_id: settings.microphone_device_id.clone(),
        };
        let (started, mut receivers) =
            SessionMixer::start(&options, consumers, 20).map_err(|e| e.to_string())?;
        mixer = Some(started);
        let speech_rx = receivers.remove(0);
        if caps.recording_enabled
            && let (Some(rx), Some(path)) = (receivers.pop(), recording_path.clone())
        {
            match start_recorder(&state.base, &settings, path, RecordingAudio::Mixed(rx)).await {
                Ok(started) => recorder = Some(started),
                Err(error) => note_recording_start_failed(app, session_id, &error, &recording_alerted, &recording_reason),
            }
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let session = engine
            .start(speech_rx, language, tx)
            .await
            .map_err(|e| e.to_string())?;
        captions = Some(session);
        events = Some(spawn_events(
            state,
            app.clone(),
            rx,
            session_id,
            translate.clone(),
        ));
        if let Some(mut voice_rx) = voice_rx {
            let app = app.clone();
            let voices = Arc::clone(&voices);
            voice_task = Some(tokio::spawn(async move {
                while let Some(label) = voice_rx.recv().await {
                    voices.on_cluster(&app, &label);
                }
            }));
        }
        if voices.active() {
            kept_voices = Some(voices);
        }
    } else if let Some(path) = recording_path.clone() {
        // Recording is all this meeting does, so without it there is nothing to start.
        recorder =
            Some(start_recorder(&state.base, &settings, path, RecordingAudio::OwnLoopback).await?);
    }

    Ok(Live {
        mixer,
        captions,
        recorder,
        events,
        session_id,
        started_at,
        translate,
        _speech: speech_guard,
        language: language.to_string(),
        voice_task,
        voices: kept_voices,
        recording_wanted,
        recording_path: recording_path.clone(),
        recording_alerted,
        recording_from_ms,
        recording_reason,
    })
}

fn note_recording_start_failed(
    app: &AppHandle,
    session_id: Uuid,
    error: &str,
    alerted: &AtomicBool,
    reason_slot: &std::sync::Mutex<FailureReason>,
) {
    tracing::warn!(%error, "recording failed to start; captions continue");
    let reason = classify_start_error(error);
    *reason_slot.lock().unwrap_or_else(|p| p.into_inner()) = reason;
    if !alerted.swap(true, Ordering::SeqCst) {
        let _ = app.emit(
            "recording-alert",
            crate::recording::alert(&kiku_core::id_n(&session_id), "stopped", reason, 0),
        );
    }
}

fn recording_watch_needed(recording_wanted: bool) -> bool {
    recording_wanted
}

fn classify_start_error(error: &str) -> FailureReason {
    let lower = error.to_ascii_lowercase();
    if lower.contains("窗口") || lower.contains("window") {
        FailureReason::WindowClosed
    } else if lower.contains("空间") || lower.contains("disk") {
        FailureReason::DiskFull
    } else if lower.contains("捕获") || lower.contains("capture") || lower.contains("屏幕") {
        FailureReason::CaptureDenied
    } else {
        FailureReason::Unknown
    }
}

/// How often a running meeting checks whether FFmpeg ended by itself.
const RECORDING_WATCH_EVERY: Duration = Duration::from_millis(500);

fn spawn_recording_watch(app: AppHandle, session_id: Uuid) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval_at(
            tokio::time::Instant::now() + RECORDING_WATCH_EVERY,
            RECORDING_WATCH_EVERY,
        );
        loop {
            tick.tick().await;
            let state = app.state::<AppState>();
            let mut live = state.live.lock().unwrap_or_else(|p| p.into_inner());
            let Some(live) = live.as_mut() else { break };
            if live.session_id != session_id {
                break;
            }
            if !live.recording_wanted {
                break;
            }
            let Some(recorder) = live.recorder.as_mut() else {
                // Start already failed and the notice was sent.
                break;
            };
            if recorder.stop_requested() {
                break;
            }
            if recorder.is_capturing() {
                continue;
            }
            let from_ms = live.started_at.elapsed().as_millis() as u64;
            let reason = recorder.failure_reason();
            *live.recording_from_ms.lock().unwrap_or_else(|p| p.into_inner()) = Some(from_ms);
            *live.recording_reason.lock().unwrap_or_else(|p| p.into_inner()) = reason;
            let first = !live.recording_alerted.swap(true, Ordering::SeqCst);
            let stderr = kiku_recording::failure::sanitized_stderr_for_log(&recorder.stderr_lines());
            tracing::warn!(
                reason = reason.as_str(),
                from_ms,
                stderr = %stderr,
                "recording ended while the meeting continued"
            );
            if first {
                let _ = app.emit(
                    "recording-alert",
                    crate::recording::alert(&kiku_core::id_n(&session_id), "stopped", reason, from_ms),
                );
            }
            break;
        }
    });
}

/// How often a running meeting logs [`log_pipeline_health`].
const HEALTH_EVERY: Duration = Duration::from_secs(30);

/// Logs the speech pipeline's health every [`HEALTH_EVERY`] while meeting `session_id` runs.
fn spawn_health(app: AppHandle, session_id: Uuid) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + HEALTH_EVERY, HEALTH_EVERY);
        loop {
            tick.tick().await;
            let state = app.state::<AppState>();
            let live = state.live.lock().unwrap_or_else(|p| p.into_inner());
            match live.as_ref() {
                Some(live) if live.session_id == session_id => live.log_health(),
                _ => break,
            }
        }
    });
}

impl Live {
    fn log_health(&self) {
        let consumers = self.mixer.as_ref().map(SessionMixer::consumers).unwrap_or_default();
        let metrics = self.captions.as_ref().map(kiku_speech::RunningCaptions::metrics);
        log_pipeline_health(self.started_at.elapsed(), &consumers, metrics.as_ref());
    }
}

/// One INFO line about the meeting's speech pipeline: audio dropped before recognition (should
/// stay 0), audio waiting for the recognizer and how fast it decodes, and caption latency.
fn log_pipeline_health(elapsed: Duration, consumers: &[ConsumerHealth], metrics: Option<&kiku_speech::CaptionMetrics>) {
    let speech = consumers.iter().find(|c| c.name == Consumer::SPEECH.name);
    let default = kiku_speech::CaptionMetrics::default();
    let m = metrics.unwrap_or(&default);
    tracing::info!(
        elapsed_s = elapsed.as_secs(),
        dropped_chunks = speech.map_or(0, |c| c.dropped),
        speech_queue_s = speech.map_or(0.0, |c| c.queued as f64 * 0.02),
        decoder_backlog_s = (m.pending_audio_seconds * 10.0).round() / 10.0,
        rtf = (m.rtf * 100.0).round() / 100.0,
        last_final_latency_ms = m.final_latency_ms,
        finals = m.final_count,
        max_audio_stall_ms = m.max_audio_stall_ms,
        slowest_label_ms = m.slowest_label_ms,
        "speech pipeline health"
    );
}

fn spawn_events(
    state: &AppState,
    app: AppHandle,
    mut rx: mpsc::UnboundedReceiver<CaptionEvent>,
    session_id: Uuid,
    translate: Arc<AtomicBool>,
) -> JoinHandle<()> {
    let storage = state.storage.clone();
    let queue = state.translation.clone();
    let settings = Arc::clone(&state.settings);
    let api = state.api.clone();
    tokio::spawn(async move {
        // The last line saved: (id, end, text), for joining a fragment to it.
        let mut last: Option<(Uuid, Duration, String)> = None;
        while let Some(event) = rx.recv().await {
            match event {
                CaptionEvent::Partial {
                    partial_text,
                    stable_text,
                } => {
                    // API mode sends both empty: "someone is speaking / being transcribed", not text.
                    let text = if stable_text.is_empty() {
                        partial_text
                    } else {
                        format!("{stable_text}{partial_text}")
                    };
                    let _ = app.emit(
                        "caption",
                        &CaptionView {
                            kind: "partial",
                            text,
                            segment_id: None,
                            start_ms: 0,
                            end_ms: 0,
                            created_at: None,
                            translating: false,
                            speaker: None,
                        },
                    );
                }
                CaptionEvent::Final {
                    text,
                    start,
                    end,
                    speaker,
                    language,
                    ..
                } => {
                    let language = if language.trim().is_empty() {
                        "und".into()
                    } else {
                        language
                    };
                    // A few characters right after a cut finish the line before (思いま / す): that
                    // line grows instead of a new one appearing. Its translation stays as it is.
                    if let Some((prev_id, prev_end, prev_text)) = &mut last
                        && let Some(joined) = kiku_core::fragment::join_fragment(prev_text, *prev_end, &text, start)
                    {
                        match storage.extend_final(*prev_id, &joined, end) {
                            Ok(()) => {
                                let _ = app.emit(
                                    "caption",
                                    &CaptionView {
                                        kind: "extend",
                                        text: joined.clone(),
                                        segment_id: Some(id_n(prev_id)),
                                        start_ms: 0,
                                        end_ms: millis(end),
                                        created_at: None,
                                        translating: false,
                                        speaker: None,
                                    },
                                );
                                *prev_end = end;
                                *prev_text = joined;
                                continue;
                            }
                            Err(e) => tracing::warn!(error = %e, "fragment was not joined; saved as its own line"),
                        }
                    }
                    let segment = TranscriptSegment {
                        id: Uuid::new_v4(),
                        session_id,
                        start,
                        end,
                        language: language.clone(),
                        text: text.clone(),
                        translation: None,
                        status: TranscriptStatus::Final,
                        confidence: None,
                        speaker: speaker.clone(),
                        created_at: now_local(),
                    };
                    let saved = storage.record_final(segment.clone());
                    if let Err(e) = &saved {
                        tracing::warn!(error = %e, "caption was not saved");
                    }
                    last = saved.is_ok().then(|| (segment.id, end, segment.text.clone()));
                    // The line first, so the queue's `Pending` event finds it in the UI.
                    let _ = app.emit(
                        "caption",
                        &CaptionView {
                            kind: "final",
                            text,
                            segment_id: Some(id_n(&segment.id)),
                            start_ms: millis(start),
                            end_ms: millis(end),
                            created_at: Some(kiku_core::time::to_iso(&segment.created_at)),
                            translating: false,
                            speaker,
                        },
                    );
                    if saved.is_ok()
                        && translate.load(Ordering::Relaxed)
                        && let Some(queue) = &queue
                    {
                        let ui = settings
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .ui_language
                            .clone();
                        let target = kiku_core::ui_target_language(&ui);
                        let model = {
                            let live = settings.lock().unwrap_or_else(|p| p.into_inner());
                            if live.uses_local_translation() {
                                live.local_translation_model().to_string()
                            } else {
                                api.read().unwrap_or_else(|p| p.into_inner()).model.clone()
                            }
                        };
                        let options = SessionTranslationOptions {
                            source_language: language.clone(),
                            target_language: target.to_string(),
                            enabled: true,
                            model,
                            prompt_version: kiku_ai::prompt_version_for(&language, target),
                        };
                        queue.enqueue(&segment, &options);
                    }
                }
                CaptionEvent::SegmentFailed {
                    start,
                    end,
                    code,
                    message,
                } => {
                    // Non-fatal: the pipeline keeps going. `session-fault` is the toast channel.
                    tracing::warn!(
                        code = %code,
                        start_ms = start.as_millis() as u64,
                        end_ms = end.as_millis() as u64,
                        %message,
                        "caption segment failed"
                    );
                    let _ = app.emit(
                        "session-fault",
                        format!("有一段语音识别失败（{code}），已跳过。"),
                    );
                }
                CaptionEvent::Faulted { message } => {
                    let _ = app.emit("session-fault", message);
                }
                CaptionEvent::State(_) => {}
            }
        }
    })
}

async fn start_recorder(
    base: &std::path::Path,
    settings: &kiku_config::UserSettings,
    path: PathBuf,
    audio: RecordingAudio,
) -> Result<ScreenRecorder, String> {
    let ffmpeg = kiku_recording::resolve(settings.ffmpeg_path.as_deref(), base)
        .ffmpeg
        .ok_or_else(|| "未找到 FFmpeg。".to_string())?;
    let capture_type = if settings.capture_type.eq_ignore_ascii_case("window") {
        CaptureTargetType::Window
    } else {
        CaptureTargetType::Screen
    };
    let mut options = RecordingOptions::new(capture_type, path, ffmpeg.clone());
    options.target_title = settings.capture_target.clone();
    if capture_type == CaptureTargetType::Screen {
        options.region = kiku_recording::preview::screen_region(options.target_title.as_deref())
            .map_err(str::to_string)?;
    }
    options.frame_rate = settings.frame_rate.max(1) as u32;
    options.encoder = kiku_recording::probe::probe_capabilities(&ffmpeg)
        .preferred_encoder()
        .into();
    tokio::task::spawn_blocking(move || ScreenRecorder::start(options, audio))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

pub async fn stop(state: &AppState, app: &AppHandle) -> Result<(), String> {
    if !state.machine.request_stop()
        && state
            .live
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none()
    {
        publish_session(state, app);
        return Ok(());
    }
    // Tell the UI and the tray immediately. The teardown below can take a moment (final captions,
    // the mixer thread, the recorder) and must not leave the stop button looking idle.
    publish_session(state, app);
    let live = state.live.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some(mut live) = live {
        if let Some(captions) = live.captions.take() {
            captions.stop().await;
        }
        if let Some(events) = live.events.take() {
            let _ = events.await;
        }
        if let Some(voice_task) = live.voice_task.take() {
            let _ = voice_task.await;
        }
        if let Some(mixer) = live.mixer.take() {
            // Joining the mix thread is blocking; keep it off the async worker and the UI thread.
            let _ = tokio::task::spawn_blocking(move || mixer.stop()).await;
        }
        let recording_result = if let Some(recorder) = live.recorder.take() {
            tokio::task::spawn_blocking(move || recorder.stop()).await.ok()
        } else {
            None
        };
        finish_recording(app, &live, recording_result.as_ref());
        state.storage.stop_session(now_local());
        if let Ok(Some(stored)) = state.store.get_session(live.session_id) {
            let _ = app.emit("meeting", MeetingView::from_stored(&stored, false));
        }
        crate::minutes::on_stop(app, live.session_id);
        drop(live);
        state.schedule_prewarm();
    } else {
        state.storage.stop_session(now_local());
        state.schedule_prewarm();
    }
    state
        .machine
        .try_transition(kiku_core::SessionState::Completed);
    state.machine.try_transition(kiku_core::SessionState::Idle);
    publish_session(state, app);
    Ok(())
}

/// After stop: drop a 0-byte file, write the sidecar, and tell the UI once if the recording
/// failed or is only partial. Captions are already saved; this never deletes a file with content.
fn finish_recording(app: &AppHandle, live: &Live, result: Option<&kiku_recording::RecordingResult>) {
    if !live.recording_wanted {
        return;
    }
    let Some(path) = live.recording_path.as_ref() else { return };
    crate::recording::remove_empty_recording(path);
    let from_ms = live
        .recording_from_ms
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .unwrap_or_else(|| live.started_at.elapsed().as_millis() as u64);
    let mut status = if let Some(result) = result {
        crate::recording::RecordingStatus::from_result(result, from_ms)
    } else {
        crate::recording::RecordingStatus {
            complete: false,
            playable: crate::recording::inspect_playable(path),
            incomplete: false,
            failed: true,
            from_ms,
            reason: live.recording_reason.lock().unwrap_or_else(|p| p.into_inner()).as_str().into(),
        }
    };
    if crate::recording::inspect_playable(path) {
        status.playable = true;
        status.failed = false;
        status.incomplete = !status.complete;
    } else {
        status.playable = false;
        status.failed = true;
        status.incomplete = false;
        status.complete = false;
    }
    if status.reason.is_empty() && !status.complete {
        status.reason = live.recording_reason.lock().unwrap_or_else(|p| p.into_inner()).as_str().into();
    }
    if let Some(dir) = path.parent()
        && let Err(e) = crate::recording::save_status(dir, &status)
    {
        tracing::warn!(error = %e, "recording status was not saved");
    }
    if status.complete {
        return;
    }
    let kind = if status.playable { "partial" } else { "failed" };
    let reason = match status.reason.as_str() {
        "capture_denied" => FailureReason::CaptureDenied,
        "window_closed" => FailureReason::WindowClosed,
        "disk_full" => FailureReason::DiskFull,
        _ => FailureReason::Unknown,
    };
    tracing::warn!(kind, reason = reason.as_str(), from_ms, playable = status.playable, "meeting recording was not complete");
    let _ = app.emit(
        "recording-alert",
        crate::recording::alert(&kiku_core::id_n(&live.session_id), kind, reason, from_ms),
    );
}

fn publish_session(state: &AppState, app: &AppHandle) {
    let _ = app.emit("session", state.machine.state().as_str());
    crate::tray::sync(app);
    crate::voice::on_meeting_state(app);
}

pub fn preflight(state: &AppState, settings: &kiku_config::UserSettings) -> PreflightReport {
    let root = state.storage_options.resolve_output_root();
    let ffmpeg = kiku_recording::resolve(settings.ffmpeg_path.as_deref(), &state.base);
    let window = settings.capture_type.eq_ignore_ascii_case("window");
    let target_ok = if window {
        settings
            .capture_target
            .as_deref()
            .is_some_and(kiku_recording::windows::window_exists)
    } else {
        kiku_recording::preview::screen_region(settings.capture_target.as_deref()).is_ok()
    };
    let sqlite_ok = state.store.initialize().is_ok();
    let writable = std::fs::create_dir_all(&root).is_ok();
    let asr = state.feature_status(settings, kiku_config::api::Feature::Asr);
    let translation = state.feature_status(settings, kiku_config::api::Feature::Translation);
    let local = crate::state::require_live_model(settings, state.coordinator.catalog());
    let mut report = evaluate_preflight(&PreflightInputs {
        speech_recognition_requested: settings.enable_speech_recognition,
        caption_mode: settings.caption_mode,
        sherpa_runtime_ok: state.runtime_present(),
        local_model_ok: local.is_ok(),
        vad_model_ok: state.model_installed(SILERO_VAD),
        asr_api_config_ok: asr.config_ok,
        asr_api_key_readable: asr.key_ok,
        speaker_labels_requested: settings.speaker_labels,
        speaker_model_ok: state.model_installed(SPEAKER_CAMPPLUS),
        sqlite_ok,
        wasapi_device_ok: default_output().is_some(),
        output_writable: writable,
        disk_ok: kiku_storage::has_at_least_gb(&root, state.minimum_free_gb),
        free_disk_gb: kiku_storage::free_gb(&root),
        required_disk_gb: state.minimum_free_gb,
        ffmpeg_ok: ffmpeg.ffmpeg.as_ref().is_some_and(|p| p.is_file()),
        encoder_ok: true,
        capture_target_ok: target_ok,
        translation_enabled: settings.translation_enabled,
        translation_config_ok: translation.config_ok,
        dpapi_key_readable: translation.key_ok,
    });
    if let Err(reason) = local {
        explain_missing_model(&mut report, reason);
    }
    if settings.enable_speech_recognition
        && settings.caption_mode == kiku_core::CaptionMode::LlmApi
        && settings.asr_language_missing()
    {
        report.checks.push(kiku_core::session::PreflightCheck {
            code: "AsrLanguage".into(),
            name: "识别语言".into(),
            severity: kiku_core::session::PreflightSeverity::Block,
            detail: "这种识别方式必须指定语言。请在「设置 → API 设置」的语音识别里选择语言。".into(),
        });
    }
    report
}

fn explain_missing_model(report: &mut PreflightReport, reason: String) {
    if let Some(check) = report
        .checks
        .iter_mut()
        .find(|c| c.code == "LocalAsrModel" && c.severity == kiku_core::session::PreflightSeverity::Block)
    {
        check.detail = reason;
    }
}

fn millis(value: Duration) -> u64 {
    value.as_millis() as u64
}

/// Turns translation on or off for the running meeting (the queue skips a disabled session).
pub fn set_live_translation(state: &AppState, enabled: bool) -> Result<(), String> {
    let mut live = state.live.lock().unwrap_or_else(|p| p.into_inner());
    let live = live.as_mut().ok_or("没有进行中的会议。")?;
    let queue = state.translation.as_ref().ok_or("翻译队列不可用。")?;
    queue.set_session_enabled(live.session_id, enabled);
    live.translate.store(enabled, Ordering::Relaxed);
    Ok(())
}

/// The running meeting's id and the instant its caption clock started.
pub fn live_timing(state: &AppState) -> Option<(Uuid, std::time::Instant)> {
    state
        .live
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map(|l| (l.session_id, l.started_at))
}

pub fn live_session_id(state: &AppState) -> Option<Uuid> {
    state
        .live
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map(|l| l.session_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiku_config::UserSettings;

    fn options(json: &str) -> StartOptions {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn health_logging_handles_a_missing_mixer_or_captions() {
        log_pipeline_health(Duration::ZERO, &[], None);
        let consumers = [
            ConsumerHealth { name: "speech", dropped: 3, queued: 1_500 },
            ConsumerHealth { name: "recording", dropped: 0, queued: 2 },
        ];
        let metrics = kiku_speech::CaptionMetrics { rtf: 0.42, pending_audio_seconds: 12.34, final_count: 7, ..Default::default() };
        log_pipeline_health(Duration::from_secs(90), &consumers, Some(&metrics));
    }

    #[test]
    fn start_options_override_only_what_the_dialog_sent() {
        let mut s = UserSettings {
            recognition_language: "ja".into(),
            record_system_audio: true,
            ..UserSettings::default()
        };
        s.microphone_device_id = Some("mic-1".into());
        options(r#"{"recognitionLanguage":"zh","translationEnabled":true}"#).apply(&mut s);
        assert_eq!(s.recognition_language, "auto");
        assert_eq!(s.local_recognition_language, "ja");
        assert!(s.translation_enabled);
        options(r#"{"localRecognitionLanguage":"en"}"#).apply(&mut s);
        assert_eq!(
            (
                s.local_recognition_language.as_str(),
                s.recognition_language.as_str()
            ),
            ("en", "auto")
        );
        options(r#"{"localRecognitionLanguage":"ko"}"#).apply(&mut s);
        assert_eq!(s.local_recognition_language, "ko");
        options(r#"{"localRecognitionLanguage":"sw"}"#).apply(&mut s);
        assert_eq!(s.local_recognition_language, "sw", "refused at preflight, never Japanese");
        assert!(s.record_system_audio);
        assert_eq!(s.microphone_device_id.as_deref(), Some("mic-1"));
    }

    #[test]
    fn a_missing_local_model_blocks_the_start_with_its_reason() {
        let mut report = evaluate_preflight(&PreflightInputs { sherpa_runtime_ok: true, vad_model_ok: true, ..Default::default() });
        explain_missing_model(&mut report, crate::state::no_local_model(""));
        assert!(report.has_blocking());
        assert!(report.checks.iter().any(|c| c.code == "LocalAsrModel" && c.detail.contains("还没有选择")));
        let mut quiet = evaluate_preflight(&PreflightInputs { speech_recognition_requested: false, ..Default::default() });
        explain_missing_model(&mut quiet, "x".into());
        assert!(quiet.checks.iter().all(|c| c.detail != "x"), "recording only needs no model");
    }

    #[test]
    fn recording_start_errors_map_to_plain_reasons() {
        assert_eq!(classify_start_error("目标窗口不存在或已关闭。"), FailureReason::WindowClosed);
        assert_eq!(classify_start_error("disk full"), FailureReason::DiskFull);
        assert_eq!(classify_start_error("无法启动 FFmpeg 进程"), FailureReason::Unknown);
    }

    #[test]
    fn recording_off_does_not_need_a_watch() {
        assert!(!recording_watch_needed(false));
        assert!(recording_watch_needed(true));
    }

    #[test]
    fn blank_values_do_not_clear_the_language_or_keep_stale_targets() {
        let mut s = UserSettings {
            recognition_language: "ja".into(),
            ..UserSettings::default()
        };
        s.capture_target = Some("old window".into());
        s.microphone_device_id = Some("mic-1".into());
        options(r#"{"recognitionLanguage":" ","captureType":"screen","captureTarget":"","recordMicrophone":true,"microphoneDeviceId":""}"#)
            .apply(&mut s);
        assert_eq!(s.recognition_language, "auto");
        assert_eq!(s.capture_type, "screen");
        assert_eq!(s.capture_target, None);
        assert!(s.record_microphone);
        // An empty id means "default device".
        assert_eq!(s.microphone_device_id, None);
    }
}
