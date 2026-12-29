//! End-to-end protocol tests over a real loopback socket: handshake checks, pairing, framing,
//! limits, and a client that streams a WAV file through a fake caption engine.

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use kiku_ai::{ApiError, Glossary, TranslationRequest, Translator};
use kiku_bridge::{BackendInfo, BridgeBackend, BridgeConfig, BridgeError, BridgeHandle, CaptionStart, Limits, TranslatorHandle};
use kiku_speech::{
    CaptionEngine, LocalVadOptions, LocalVadPipeline, OfflineTranscriber, SpeechError, SpeechSegment, VadFactory, VoiceActivityDetector,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const EXT: &str = "hkecogglihmaongcojejjckbpjaembog";
const ORIGIN: &str = "chrome-extension://hkecogglihmaongcojejjckbpjaembog";
const TOKEN: &str = "ABCD-EFGH-JKMN-PQRS-TVWX";

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ----- fake engine -----

/// Energy VAD: 20 ms frames above 0.05 RMS are speech; 200 ms of silence closes a segment.
struct EnergyVad {
    fed: usize,
    frame: Vec<f32>,
    open: Option<(usize, Vec<f32>)>,
    silence: usize,
    done: Vec<SpeechSegment>,
}

impl EnergyVad {
    fn factory() -> VadFactory {
        Arc::new(|| Ok(Box::new(EnergyVad { fed: 0, frame: Vec::new(), open: None, silence: 0, done: Vec::new() }) as Box<dyn VoiceActivityDetector>))
    }

    fn close(&mut self) {
        if let Some((start, samples)) = self.open.take() {
            self.done.push(SpeechSegment { start: Duration::from_secs_f64(start as f64 / 16_000.0), samples });
        }
        self.silence = 0;
    }
}

impl VoiceActivityDetector for EnergyVad {
    fn accept(&mut self, samples: &[f32]) {
        for &s in samples {
            self.frame.push(s);
            if self.frame.len() < 320 {
                continue;
            }
            let rms = (self.frame.iter().map(|x| x * x).sum::<f32>() / 320.0).sqrt();
            let frame = std::mem::take(&mut self.frame);
            let start = self.fed;
            self.fed += 320;
            if rms > 0.05 {
                self.silence = 0;
                self.open.get_or_insert_with(|| (start, Vec::new())).1.extend_from_slice(&frame);
            } else if let Some((_, samples)) = self.open.as_mut() {
                samples.extend_from_slice(&frame);
                self.silence += 320;
                if self.silence >= 3_200 {
                    self.close();
                }
            }
        }
    }
    fn flush(&mut self) {
        self.close();
    }
    fn pop(&mut self) -> Option<SpeechSegment> {
        if self.done.is_empty() { None } else { Some(self.done.remove(0)) }
    }
    fn is_speech(&self) -> bool {
        self.open.is_some()
    }
}

/// "speech N.N s" for each segment.
struct LengthTranscriber;
impl OfflineTranscriber for LengthTranscriber {
    fn transcribe(&self, samples: &[f32]) -> Result<String, SpeechError> {
        Ok(format!("speech {:.1} s", samples.len() as f64 / 16_000.0))
    }
}

/// Echoes numbered lines as `[n] <target>:<text>`, single lines as `<target>:<text>`.
struct EchoTranslator;
#[async_trait]
impl Translator for EchoTranslator {
    async fn translate(&self, req: &TranslationRequest) -> Result<String, ApiError> {
        Ok(req
            .text
            .lines()
            .map(|l| match l.strip_prefix('[').and_then(|r| r.split_once("] ")) {
                Some((n, t)) => format!("[{n}] {}:{t}", req.target_language),
                None => format!("{}:{l}", req.target_language),
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

struct FakeBackend {
    translation: bool,
    meeting: AtomicBool,
}

#[async_trait]
impl BridgeBackend for FakeBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo { mode: "local".into(), languages: vec!["ja".into(), "en".into()] }
    }
    fn audio_unavailable(&self) -> Option<String> {
        self.meeting.load(Ordering::SeqCst).then(|| "a meeting is recording".to_string())
    }
    async fn start_captions(&self, language: &str) -> Result<CaptionStart, BridgeError> {
        if language == "xx" {
            return Err(BridgeError::new("model_not_found", "no model for xx"));
        }
        let pipeline = LocalVadPipeline::new(Arc::new(LengthTranscriber), EnergyVad::factory())
            .with_options(LocalVadOptions { partial_interval: Duration::from_millis(100), ..Default::default() });
        Ok(CaptionStart { engine: CaptionEngine::Local(pipeline), language: language.to_string(), lease: None })
    }
    fn translator(&self) -> Option<TranslatorHandle> {
        self.translation.then(|| TranslatorHandle { translator: Arc::new(EchoTranslator), model: "m".into(), glossary: Arc::new(|_| Glossary::default()) })
    }
}

// ----- helpers -----

async fn server_with(limits: Limits, backend: Arc<FakeBackend>) -> BridgeHandle {
    kiku_bridge::start(
        BridgeConfig { port: 0, token: TOKEN.into(), allowed_extensions: vec![EXT.into()], limits, server_name: "test".into() },
        backend,
    )
    .await
    .unwrap()
}

fn backend(translation: bool) -> Arc<FakeBackend> {
    Arc::new(FakeBackend { translation, meeting: AtomicBool::new(false) })
}

fn fast_limits() -> Limits {
    Limits { audio_rate_factor: 1_000.0, audio_burst: Duration::from_secs(600), ..Limits::default() }
}

async fn connect(h: &BridgeHandle, origin: Option<&str>, host: Option<&str>) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let mut req = format!("ws://{}/", h.local_addr()).into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("Origin", o.parse().unwrap());
    }
    if let Some(host) = host {
        req.headers_mut().insert("Host", host.parse().unwrap());
    }
    tokio_tungstenite::connect_async(req).await.map(|(ws, _)| ws)
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::text(v.to_string())).await.unwrap();
}

/// The next JSON message, or `None` when the server closed (`Some(close code)` in `closed`).
async fn recv(ws: &mut Ws) -> Option<Value> {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("timed out waiting for the server") {
            Some(Ok(Message::Text(t))) => return Some(serde_json::from_str(t.as_str()).unwrap()),
            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return None,
            Some(Ok(_)) => continue,
        }
    }
}

async fn close_code(ws: &mut Ws) -> Option<u16> {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("timed out waiting for close") {
            Some(Ok(Message::Close(Some(f)))) => return Some(u16::from(f.code)),
            Some(Ok(Message::Close(None))) | None | Some(Err(_)) => return None,
            Some(Ok(_)) => continue,
        }
    }
}

async fn paired(h: &BridgeHandle) -> (Ws, Value) {
    let mut ws = connect(h, Some(ORIGIN), None).await.unwrap();
    send(&mut ws, json!({"type": "hello", "protocol": 1, "token": TOKEN.to_lowercase(), "client": "test"})).await;
    let welcome = recv(&mut ws).await.unwrap();
    assert_eq!(welcome["type"], "welcome", "{welcome}");
    (ws, welcome)
}

/// Tone bursts (`seconds` long) separated by 1 s of silence, as a WAV file.
fn burst_wav(dir: &std::path::Path, bursts: &[f64]) -> std::path::PathBuf {
    let mut pcm = vec![0i16; 8_000];
    for &secs in bursts {
        let n = (secs * 16_000.0) as usize;
        pcm.extend((0..n).map(|i| ((i as f64 * 2.0 * std::f64::consts::PI * 440.0 / 16_000.0).sin() * 12_000.0) as i16));
        pcm.extend(std::iter::repeat_n(0i16, 16_000));
    }
    let path = dir.join("bursts.wav");
    kiku_speech::write_test_wav(&path, &pcm).unwrap();
    path
}

// ----- tests -----

#[tokio::test]
async fn foreign_origins_and_hosts_are_refused_at_the_handshake() {
    let h = server_with(Limits::default(), backend(true)).await;
    for origin in [None, Some("https://www.youtube.com"), Some("null"), Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")] {
        let err = connect(&h, origin, None).await.expect_err("handshake must fail");
        assert!(err.to_string().contains("403"), "{origin:?}: {err}");
    }
    let rebinding = connect(&h, Some(ORIGIN), Some(&format!("evil.example:{}", h.local_addr().port()))).await;
    assert!(rebinding.is_err(), "a DNS-rebinding Host is refused");
    let localhost = connect(&h, Some(ORIGIN), Some(&format!("localhost:{}", h.local_addr().port()))).await;
    assert!(localhost.is_ok());
    assert!(h.status().rejected >= 5);
    h.shutdown().await;
}

#[tokio::test]
async fn a_wrong_token_closes_and_repeated_failures_lock_out() {
    let limits = Limits { max_auth_failures: 2, ..Limits::default() };
    let h = server_with(limits, backend(true)).await;
    for _ in 0..2 {
        let mut ws = connect(&h, Some(ORIGIN), None).await.unwrap();
        send(&mut ws, json!({"type": "hello", "protocol": 1, "token": "WRNG-WRNG-WRNG-WRNG-WRNG"})).await;
        assert_eq!(recv(&mut ws).await.unwrap()["code"], "unauthorized");
        assert_eq!(close_code(&mut ws).await, Some(4401));
    }
    // The right token is refused too until the window passes.
    let mut ws = connect(&h, Some(ORIGIN), None).await.unwrap();
    send(&mut ws, json!({"type": "hello", "protocol": 1, "token": TOKEN})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "rate_limited");
    assert_eq!(h.status().clients, 0);
    h.shutdown().await;
}

#[tokio::test]
async fn hello_comes_first_in_time_and_in_the_right_version() {
    let limits = Limits { hello_timeout: Duration::from_millis(300), ..Limits::default() };
    let h = server_with(limits, backend(true)).await;
    let mut ws = connect(&h, Some(ORIGIN), None).await.unwrap();
    send(&mut ws, json!({"type": "start_audio", "language": "ja"})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "unauthorized");

    let mut ws = connect(&h, Some(ORIGIN), None).await.unwrap();
    assert_eq!(close_code(&mut ws).await, Some(4401), "silence past the hello timeout closes");

    let mut ws = connect(&h, Some(ORIGIN), None).await.unwrap();
    send(&mut ws, json!({"type": "hello", "protocol": 99, "token": TOKEN})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "protocol_version");

    let mut ws = connect(&h, Some(ORIGIN), None).await.unwrap();
    send(&mut ws, json!({"type": "hello", "protocol": 1, "token": ""})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "unauthorized");
    h.shutdown().await;
}

#[tokio::test]
async fn an_empty_server_token_refuses_everyone() {
    let h = kiku_bridge::start(
        BridgeConfig { port: 0, token: String::new(), allowed_extensions: vec![EXT.into()], limits: Limits::default(), server_name: "t".into() },
        backend(true),
    )
    .await
    .unwrap();
    let mut ws = connect(&h, Some(ORIGIN), None).await.unwrap();
    send(&mut ws, json!({"type": "hello", "protocol": 1, "token": ""})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "unauthorized");
    h.shutdown().await;
}

#[tokio::test]
async fn welcome_says_what_the_server_can_do_without_secrets() {
    let h = server_with(Limits::default(), backend(true)).await;
    let (mut ws, welcome) = paired(&h).await;
    assert_eq!(welcome["mode"], "local");
    assert_eq!(welcome["translation"], true);
    assert_eq!(welcome["audio"]["available"], true);
    let text = welcome.to_string().to_lowercase();
    assert!(!text.contains("key") && !text.contains("http") && !text.contains("model"), "{text}");
    send(&mut ws, json!({"type": "ping", "t": 5})).await;
    assert_eq!(recv(&mut ws).await.unwrap(), json!({"type": "pong", "t": 5.0}));
    send(&mut ws, json!({"type": "hello", "protocol": 1, "token": TOKEN})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "bad_message");
    assert_eq!(h.status().clients, 1);
    h.shutdown().await;
}

#[tokio::test]
async fn streams_a_wav_file_and_receives_captions_and_translations() {
    let dir = tempfile::tempdir().unwrap();
    let wav = burst_wav(dir.path(), &[1.0, 2.0, 1.5]);
    let pcm = kiku_speech::read_pcm16_mono(&wav).unwrap();

    let h = server_with(fast_limits(), backend(true)).await;
    let (mut ws, _) = paired(&h).await;
    send(&mut ws, json!({"type": "start_audio", "language": "ja", "target_language": "zh", "translate": true})).await;
    let started = recv(&mut ws).await.unwrap();
    assert_eq!(started, json!({"type": "audio_started", "language": "ja", "mode": "local"}));
    assert!(h.status().audio_active);
    for chunk in pcm.chunks(1_600) {
        let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
        ws.send(Message::binary(bytes)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    send(&mut ws, json!({"type": "stop_audio"})).await;

    let mut finals = Vec::new();
    let mut translations = Vec::new();
    let mut partials = 0;
    loop {
        let m = recv(&mut ws).await.expect("connection stays open");
        match m["type"].as_str().unwrap() {
            "partial" => partials += 1,
            "final" => finals.push(m),
            "translation" => translations.push(m),
            "audio_stopped" => {
                assert_eq!(m["reason"], "stopped");
                break;
            }
            other => panic!("unexpected {other}: {m}"),
        }
    }
    let texts: Vec<&str> = finals.iter().map(|f| f["text"].as_str().unwrap()).collect();
    assert_eq!(texts.len(), 3, "{texts:?}");
    for (f, secs) in finals.iter().zip([1.0, 2.0, 1.5]) {
        let len = f["end"].as_f64().unwrap() - f["start"].as_f64().unwrap();
        assert!((len - secs).abs() < 0.35, "{f}");
        assert_eq!(f["language"], "ja");
    }
    assert!(finals[0]["start"].as_f64().unwrap() > 0.4 && finals[0]["start"].as_f64().unwrap() < 0.6);
    assert_eq!(finals.iter().map(|f| f["seq"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 2, 3]);
    let mut seqs: Vec<u64> = translations.iter().map(|t| t["seq"].as_u64().unwrap()).collect();
    seqs.sort();
    assert_eq!(seqs, [1, 2, 3]);
    for t in &translations {
        let seq = t["seq"].as_u64().unwrap() as usize;
        assert_eq!(t["text"], format!("zh:{}", texts[seq - 1]));
    }
    let _ = partials; // timing-dependent with audio faster than real time
    // The slot is free again: a new session can start on the same connection.
    send(&mut ws, json!({"type": "start_audio", "language": "en"})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["type"], "audio_started");
    h.shutdown().await;
}

#[tokio::test]
async fn translate_requests_are_batched_and_answered_by_id() {
    let h = server_with(Limits::default(), backend(true)).await;
    let (mut ws, _) = paired(&h).await;
    send(
        &mut ws,
        json!({"type": "translate", "req_id": 42, "source_language": "en", "target_language": "ja",
               "cues": [{"id": 1, "text": "Hello"}, {"id": 2, "text": "there"}], "context": ["Before"]}),
    )
    .await;
    let m = recv(&mut ws).await.unwrap();
    assert_eq!(m, json!({"type": "translated", "req_id": 42, "cues": [{"id": 1, "text": "ja:Hello"}, {"id": 2, "text": "ja:there"}]}));

    send(&mut ws, json!({"type": "translate", "req_id": 1, "source_language": "en", "target_language": "ja", "cues": []})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "too_many_cues");
    h.shutdown().await;

    let h = server_with(Limits::default(), backend(false)).await;
    let (mut ws, welcome) = paired(&h).await;
    assert_eq!(welcome["translation"], false);
    send(&mut ws, json!({"type": "translate", "req_id": 3, "source_language": "en", "target_language": "ja", "cues": [{"id": 1, "text": "x"}]})).await;
    let m = recv(&mut ws).await.unwrap();
    assert_eq!((m["code"].as_str(), m["req_id"].as_u64()), (Some("translation_unavailable"), Some(3)));
    send(&mut ws, json!({"type": "start_audio", "language": "ja", "target_language": "zh", "translate": true})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "translation_unavailable");
    h.shutdown().await;
}

#[tokio::test]
async fn translation_rate_is_limited_per_connection() {
    let limits = Limits { translate_per_minute: 2, ..Limits::default() };
    let h = server_with(limits, backend(true)).await;
    let (mut ws, _) = paired(&h).await;
    let mut codes = Vec::new();
    for id in 0..3 {
        send(&mut ws, json!({"type": "translate", "req_id": id, "source_language": "en", "target_language": "ja", "cues": [{"id": 1, "text": "x"}]})).await;
    }
    for _ in 0..3 {
        let m = recv(&mut ws).await.unwrap();
        codes.push(m["code"].as_str().unwrap_or(m["type"].as_str().unwrap()).to_string());
    }
    codes.sort();
    assert_eq!(codes, ["rate_limited", "translated", "translated"]);
    h.shutdown().await;
}

#[tokio::test]
async fn framing_errors_are_reported_and_oversized_frames_close() {
    let h = server_with(Limits::default(), backend(true)).await;
    let (mut ws, _) = paired(&h).await;
    ws.send(Message::binary(vec![0u8; 320])).await.unwrap();
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "no_audio_session");
    send(&mut ws, json!({"type": "start_audio", "language": "ja"})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["type"], "audio_started");
    ws.send(Message::binary(vec![0u8; 3])).await.unwrap();
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "bad_audio");
    send(&mut ws, json!({"type": "nonsense"})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "bad_message");
    send(&mut ws, json!({"type": "start_audio", "language": "../../etc"})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "bad_language");
    let big = json!({"type": "ping", "pad": "x".repeat(65 * 1024)});
    let _ = ws.send(Message::text(big.to_string())).await;
    let mut saw_close = false;
    while let Ok(Some(msg)) = tokio::time::timeout(Duration::from_secs(10), ws.next()).await {
        match msg {
            Ok(Message::Close(Some(f))) => {
                assert_eq!(u16::from(f.code), 4413);
                saw_close = true;
                break;
            }
            Ok(_) => continue,
            Err(_) => {
                saw_close = true;
                break;
            }
        }
    }
    assert!(saw_close);
    h.shutdown().await;
}

#[tokio::test]
async fn audio_faster_than_real_time_is_dropped() {
    let limits = Limits { audio_rate_factor: 1.0, audio_burst: Duration::from_secs(1), ..Limits::default() };
    let h = server_with(limits, backend(true)).await;
    let (mut ws, _) = paired(&h).await;
    send(&mut ws, json!({"type": "start_audio", "language": "ja"})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["type"], "audio_started");
    for _ in 0..30 {
        ws.send(Message::binary(vec![0u8; 3_200])).await.unwrap();
    }
    let mut warned = false;
    for _ in 0..5 {
        let m = recv(&mut ws).await.unwrap();
        if m["code"] == "audio_rate" {
            warned = true;
            break;
        }
    }
    assert!(warned);
    send(&mut ws, json!({"type": "status"})).await;
    loop {
        let m = recv(&mut ws).await.unwrap();
        if m["type"] == "status" {
            assert!(m["dropped_audio_seconds"].as_f64().unwrap() > 1.0, "{m}");
            break;
        }
    }
    h.shutdown().await;
}

#[tokio::test]
async fn one_audio_session_at_a_time_and_meetings_take_priority() {
    let b = backend(true);
    let h = server_with(fast_limits(), b.clone()).await;
    let (mut a, _) = paired(&h).await;
    let (mut c, _) = paired(&h).await;
    send(&mut a, json!({"type": "start_audio", "language": "ja"})).await;
    assert_eq!(recv(&mut a).await.unwrap()["type"], "audio_started");
    send(&mut c, json!({"type": "start_audio", "language": "ja"})).await;
    assert_eq!(recv(&mut c).await.unwrap()["code"], "audio_busy");

    // The app starts a meeting: the running session ends and new ones are refused.
    b.meeting.store(true, Ordering::SeqCst);
    h.stop_audio("meeting_started");
    loop {
        let m = recv(&mut a).await.unwrap();
        if m["type"] == "audio_stopped" {
            assert_eq!(m["reason"], "meeting_started");
            break;
        }
    }
    send(&mut c, json!({"type": "start_audio", "language": "ja"})).await;
    let m = recv(&mut c).await.unwrap();
    assert_eq!((m["code"].as_str(), m["message"].as_str()), (Some("audio_unavailable"), Some("a meeting is recording")));
    b.meeting.store(false, Ordering::SeqCst);
    send(&mut c, json!({"type": "start_audio", "language": "xx"})).await;
    assert_eq!(recv(&mut c).await.unwrap()["code"], "model_not_found");
    send(&mut c, json!({"type": "start_audio", "language": "ja"})).await;
    assert_eq!(recv(&mut c).await.unwrap()["type"], "audio_started");
    // Disconnecting frees the slot.
    drop(c);
    for _ in 0..100 {
        if !h.status().audio_active {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!h.status().audio_active);
    h.shutdown().await;
}

#[tokio::test]
async fn a_new_token_disconnects_paired_clients() {
    let h = server_with(Limits::default(), backend(true)).await;
    let (mut ws, _) = paired(&h).await;
    h.set_token("NEWT-OKEN-NEWT-OKEN-NEWT");
    assert_eq!(close_code(&mut ws).await, Some(4403));
    let mut ws = connect(&h, Some(ORIGIN), None).await.unwrap();
    send(&mut ws, json!({"type": "hello", "protocol": 1, "token": TOKEN})).await;
    assert_eq!(recv(&mut ws).await.unwrap()["code"], "unauthorized");
    h.set_allowed_extensions(vec![]);
    assert!(connect(&h, Some(ORIGIN), None).await.is_err(), "removed from the allow list");
    h.shutdown().await;
}

#[tokio::test]
async fn the_connection_limit_holds() {
    let limits = Limits { max_connections: 2, ..Limits::default() };
    let h = server_with(limits, backend(true)).await;
    let (_a, _) = paired(&h).await;
    let (_b, _) = paired(&h).await;
    assert!(connect(&h, Some(ORIGIN), None).await.is_err());
    h.shutdown().await;
}

#[tokio::test]
async fn binds_loopback_only() {
    let h = server_with(Limits::default(), backend(true)).await;
    assert!(h.local_addr().ip().is_loopback());
    h.shutdown().await;
}
