//! The listener: 127.0.0.1 only, one task per connection, at most one audio session at a time.

use crate::auth::{check_origin, host_allowed, token_matches, FailureLimiter, TokenBucket};
use crate::backend::BridgeBackend;
use crate::protocol::{close, decode_pcm, parse_client, AudioAvailability, ClientMessage, Limits, ServerMessage, PROTOCOL_VERSION, SAMPLE_RATE};
use crate::session::{self, send, send_lossy, Out, SessionParams, StopReason};
use futures_util::{SinkExt, StreamExt};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

/// Frames queued per connection towards the browser.
const OUT_QUEUE: usize = 256;
/// Audio chunks queued towards the caption engine (~25 s of 100 ms frames); a full queue drops.
const AUDIO_QUEUE: usize = 256;

#[derive(Debug, Clone)]
pub struct BridgeConfig {
    /// 0 picks a free port (tests).
    pub port: u16,
    /// The pairing token. Empty refuses every client.
    pub token: String,
    pub allowed_extensions: Vec<String>,
    pub limits: Limits,
    /// Shown to the extension, e.g. `KikuCaption 0.1.0`.
    pub server_name: String,
}

/// Live numbers for the settings page and `kiku-cli serve`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BridgeStatus {
    pub port: u16,
    /// Open connections, authenticated or not.
    pub connections: usize,
    /// Connections that passed `hello`.
    pub clients: usize,
    pub audio_active: bool,
    /// Rejected handshakes and hellos since start.
    pub rejected: u64,
}

struct AudioSlot {
    conn: u64,
    stop: CancellationToken,
    reason: StopReason,
}

struct Shared {
    port: u16,
    token: RwLock<String>,
    allowed: RwLock<Vec<String>>,
    limits: Limits,
    server_name: String,
    backend: Arc<dyn BridgeBackend>,
    failures: FailureLimiter,
    connections: AtomicUsize,
    clients: AtomicUsize,
    rejected: AtomicU64,
    /// Bumped to disconnect every client (new token, changed allow list).
    revoke: watch::Sender<u64>,
    audio: Mutex<Option<AudioSlot>>,
    next_conn: AtomicU64,
    cancel: CancellationToken,
}

impl Shared {
    fn audio_availability(&self) -> AudioAvailability {
        match self.backend.audio_unavailable() {
            Some(reason) => AudioAvailability { available: false, reason: Some(reason) },
            None => AudioAvailability { available: true, reason: None },
        }
    }

    fn reject(&self) {
        self.rejected.fetch_add(1, Ordering::Relaxed);
    }
}

/// A running server. Dropping it stops the listener and every connection.
pub struct BridgeHandle {
    shared: Arc<Shared>,
    addr: SocketAddr,
    task: Option<JoinHandle<()>>,
}

impl BridgeHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Replaces the pairing token and disconnects every client (they must pair again).
    pub fn set_token(&self, token: &str) {
        *self.shared.token.write().unwrap_or_else(|p| p.into_inner()) = token.to_string();
        self.shared.revoke.send_modify(|g| *g += 1);
    }

    /// Replaces the allowed extension IDs and disconnects every client.
    pub fn set_allowed_extensions(&self, ids: Vec<String>) {
        *self.shared.allowed.write().unwrap_or_else(|p| p.into_inner()) = ids;
        self.shared.revoke.send_modify(|g| *g += 1);
    }

    /// Ends the running audio session, if any (the extension gets `audio_stopped` with `reason`).
    pub fn stop_audio(&self, reason: &str) {
        stop_audio_slot(&self.shared, None, reason);
    }

    pub fn status(&self) -> BridgeStatus {
        let s = &self.shared;
        BridgeStatus {
            port: s.port,
            connections: s.connections.load(Ordering::Relaxed),
            clients: s.clients.load(Ordering::Relaxed),
            audio_active: s.audio.lock().map(|a| a.is_some()).unwrap_or(false),
            rejected: s.rejected.load(Ordering::Relaxed),
        }
    }

    /// Stops accepting, closes every connection and waits (bounded) for them to finish.
    pub async fn shutdown(mut self) {
        self.shared.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(20), task).await;
        }
    }
}

impl Drop for BridgeHandle {
    fn drop(&mut self) {
        self.shared.cancel.cancel();
    }
}

/// Binds `127.0.0.1:<port>` and starts accepting on the current Tokio runtime.
pub async fn start(config: BridgeConfig, backend: Arc<dyn BridgeBackend>) -> std::io::Result<BridgeHandle> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port)).await?;
    let addr = listener.local_addr()?;
    let shared = Arc::new(Shared {
        port: addr.port(),
        token: RwLock::new(config.token),
        allowed: RwLock::new(config.allowed_extensions),
        failures: FailureLimiter::new(config.limits.max_auth_failures, config.limits.failure_window),
        limits: config.limits,
        server_name: config.server_name,
        backend,
        connections: AtomicUsize::new(0),
        clients: AtomicUsize::new(0),
        rejected: AtomicU64::new(0),
        revoke: watch::Sender::new(0),
        audio: Mutex::new(None),
        next_conn: AtomicU64::new(1),
        cancel: CancellationToken::new(),
    });
    tracing::info!(port = addr.port(), "browser bridge listening on 127.0.0.1");
    let task = tokio::spawn(accept_loop(listener, shared.clone()));
    Ok(BridgeHandle { shared, addr, task: Some(task) })
}

async fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    let mut tasks = JoinSet::new();
    loop {
        while tasks.try_join_next().is_some() {}
        let accepted = tokio::select! {
            _ = shared.cancel.cancelled() => break,
            r = listener.accept() => r,
        };
        let (stream, peer) = match accepted {
            Ok(pair) => pair,
            Err(e) => {
                tracing::warn!(error = %e, "browser bridge accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        if shared.connections.load(Ordering::Relaxed) >= shared.limits.max_connections {
            tracing::info!("browser bridge: connection limit reached");
            shared.reject();
            continue;
        }
        shared.connections.fetch_add(1, Ordering::Relaxed);
        let id = shared.next_conn.fetch_add(1, Ordering::Relaxed);
        let s = shared.clone();
        tasks.spawn(async move {
            let _count = CountGuard(&s.connections);
            serve(s.clone(), stream, id).await;
        });
    }
    drop(listener);
    stop_audio_slot(&shared, None, "shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(15), async { while tasks.join_next().await.is_some() {} }).await;
    tracing::info!("browser bridge stopped");
}

struct CountGuard<'a>(&'a AtomicUsize);

impl Drop for CountGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn forbidden(reason: &str) -> ErrorResponse {
    let mut r = ErrorResponse::new(Some(reason.to_string()));
    *r.status_mut() = StatusCode::FORBIDDEN;
    r
}

fn close_frame(code: u16, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame { code: CloseCode::from(code), reason: reason.into() }))
}

/// `conn`: only stop the slot owned by that connection (`None`: whichever is running).
fn stop_audio_slot(shared: &Shared, conn: Option<u64>, reason: &str) {
    let guard = shared.audio.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(slot) = guard.as_ref()
        && conn.is_none_or(|c| c == slot.conn)
    {
        if let Ok(mut r) = slot.reason.lock()
            && r.is_empty()
        {
            *r = reason.to_string();
        }
        slot.stop.cancel();
    }
}

/// Frees the audio slot if it still belongs to the session identified by its `reason` cell.
fn release_slot(shared: &Shared, mine: &StopReason) {
    let mut slot = shared.audio.lock().unwrap_or_else(|p| p.into_inner());
    if slot.as_ref().is_some_and(|s| Arc::ptr_eq(&s.reason, mine)) {
        *slot = None;
    }
}

async fn serve(shared: Arc<Shared>, stream: TcpStream, conn: u64) {
    let _ = stream.set_nodelay(true);
    let limits = shared.limits.clone();
    let port = shared.port;
    let allowed = shared.allowed.read().unwrap_or_else(|p| p.into_inner()).clone();
    let extension: Arc<Mutex<Option<String>>> = Arc::default();
    let cell = extension.clone();
    let callback = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        if !host_allowed(header("host"), port) {
            return Err(forbidden("host not allowed"));
        }
        match check_origin(header("origin"), &allowed) {
            Ok(id) => {
                *cell.lock().unwrap_or_else(|p| p.into_inner()) = Some(id.to_string());
                Ok(resp)
            }
            Err(_) => Err(forbidden("origin not allowed")),
        }
    };
    let ws_config = WebSocketConfig::default()
        .max_message_size(Some(limits.max_text_bytes.max(limits.max_binary_bytes) + 1024))
        .max_frame_size(Some(limits.max_text_bytes.max(limits.max_binary_bytes) + 1024));
    let ws = match tokio::time::timeout(limits.hello_timeout, tokio_tungstenite::accept_hdr_async_with_config(stream, callback, Some(ws_config))).await {
        Ok(Ok(ws)) => ws,
        Ok(Err(_)) | Err(_) => {
            // A web page probing localhost, a wrong host name, or a plain HTTP request.
            shared.reject();
            tracing::debug!("browser bridge: handshake refused");
            return;
        }
    };
    let extension_id = extension.lock().unwrap_or_else(|p| p.into_inner()).clone().unwrap_or_default();
    let (mut sink, mut stream) = ws.split();
    let (out, mut out_rx) = mpsc::channel::<Message>(OUT_QUEUE);
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let closing = matches!(msg, Message::Close(_));
            if sink.send(msg).await.is_err() || closing {
                break;
            }
        }
        let _ = sink.close().await;
    });

    // ----- hello -----
    let hello = tokio::time::timeout(limits.hello_timeout, stream.next()).await;
    let token_ok = match hello {
        Ok(Some(Ok(Message::Text(t)))) => match parse_client(t.as_str(), &limits) {
            Ok(ClientMessage::Hello { protocol, token, .. }) => {
                if !shared.failures.allows() {
                    shared.reject();
                    send(&out, &ServerMessage::error("rate_limited", "too many failed attempts; try again later")).await;
                    Err(close::RATE_LIMITED)
                } else if protocol != PROTOCOL_VERSION {
                    send(&out, &ServerMessage::error("protocol_version", format!("server speaks protocol {PROTOCOL_VERSION}"))).await;
                    Err(close::PROTOCOL)
                } else if !token_matches(&shared.token.read().unwrap_or_else(|p| p.into_inner()), &token) {
                    shared.failures.record();
                    shared.reject();
                    tracing::info!(extension = %extension_id, "browser bridge: wrong pairing token");
                    send(&out, &ServerMessage::error("unauthorized", "pairing token does not match")).await;
                    Err(close::UNAUTHORIZED)
                } else {
                    Ok(())
                }
            }
            Ok(_) | Err(_) => {
                send(&out, &ServerMessage::error("unauthorized", "first message must be hello")).await;
                Err(close::UNAUTHORIZED)
            }
        },
        _ => Err(close::UNAUTHORIZED),
    };
    if let Err(code) = token_ok {
        let _ = out.send(close_frame(code, "unauthorized")).await;
        drop(out);
        let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
        return;
    }
    shared.clients.fetch_add(1, Ordering::Relaxed);
    let _client = CountGuard(&shared.clients);
    tracing::info!(extension = %extension_id, conn, "browser bridge: client paired");
    let info = shared.backend.info();
    send(
        &out,
        &ServerMessage::Welcome {
            protocol: PROTOCOL_VERSION,
            server: shared.server_name.clone(),
            mode: info.mode.clone(),
            languages: info.languages.clone(),
            audio: shared.audio_availability(),
            translation: shared.backend.translator().is_some(),
        },
    )
    .await;

    let mut conn_state = Connection {
        shared: shared.clone(),
        conn,
        out: out.clone(),
        audio: None,
        sessions: Vec::new(),
        messages: TokenBucket::new(limits.messages_per_second as f64, limits.messages_per_second as f64 * 2.0),
        translations: Arc::new(Semaphore::new(limits.max_translate_inflight.max(1))),
        translate_rate: TokenBucket::new(limits.translate_per_minute as f64 / 60.0, limits.translate_per_minute as f64),
        dropped_samples: 0,
        mode: info.mode,
    };
    let mut revoke = shared.revoke.subscribe();
    let close_code = loop {
        let msg = tokio::select! {
            _ = shared.cancel.cancelled() => break Some((close::SHUTDOWN, "shutdown")),
            _ = revoke.changed() => break Some((close::REVOKED, "pairing changed")),
            msg = stream.next() => msg,
        };
        let msg = match msg {
            None | Some(Err(_)) => break None,
            Some(Ok(m)) => m,
        };
        if !conn_state.messages.take(1.0) {
            send(&out, &ServerMessage::error("rate_limited", "too many messages")).await;
            break Some((close::RATE_LIMITED, "rate limited"));
        }
        match msg {
            Message::Text(t) => match parse_client(t.as_str(), &limits) {
                Ok(m) => conn_state.handle(m).await,
                Err(e) if e.code == "too_large" => {
                    send(&out, &ServerMessage::error(e.code, e.message)).await;
                    break Some((close::TOO_LARGE, "too large"));
                }
                Err(e) => send(&out, &ServerMessage::error(e.code, e.message)).await,
            },
            Message::Binary(b) => {
                if let Some(code) = conn_state.audio_frame(&b) {
                    break Some((code, "bad audio"));
                }
            }
            Message::Close(_) => break None,
            _ => {}
        }
    };
    conn_state.end().await;
    if let Some((code, reason)) = close_code {
        let _ = out.send(close_frame(code, reason)).await;
    }
    drop(conn_state);
    drop(out);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    tracing::info!(conn, "browser bridge: client disconnected");
}

struct AudioInput {
    tx: mpsc::Sender<Result<Arc<[i16]>, String>>,
    bucket: TokenBucket,
    rate_warned: bool,
}

struct Connection {
    shared: Arc<Shared>,
    conn: u64,
    out: Out,
    audio: Option<AudioInput>,
    /// Session tasks of this connection (running or stopping); awaited at disconnect.
    sessions: Vec<JoinHandle<()>>,
    messages: TokenBucket,
    translations: Arc<Semaphore>,
    translate_rate: TokenBucket,
    dropped_samples: u64,
    mode: String,
}

impl Connection {
    async fn handle(&mut self, msg: ClientMessage) {
        match msg {
            ClientMessage::Hello { .. } => send(&self.out, &ServerMessage::error("bad_message", "already paired")).await,
            ClientMessage::Ping { t } => send(&self.out, &ServerMessage::Pong { t }).await,
            ClientMessage::Status {} => {
                let msg = ServerMessage::Status {
                    audio_active: self.audio.is_some(),
                    audio: self.shared.audio_availability(),
                    translation: self.shared.backend.translator().is_some(),
                    dropped_audio_seconds: self.dropped_samples as f64 / f64::from(SAMPLE_RATE),
                };
                send(&self.out, &msg).await;
            }
            ClientMessage::StartAudio { language, target_language, translate } => {
                if let Err(e) = self.start_audio(&language, target_language, translate).await {
                    send(&self.out, &e).await;
                }
            }
            ClientMessage::StopAudio {} => self.stop_audio("stopped"),
            ClientMessage::Translate { req_id, source_language, target_language, cues, context } => {
                let reply_error = |code: &str, message: &str| ServerMessage::Error { code: code.into(), message: message.into(), req_id: Some(req_id) };
                let Some(translator) = self.shared.backend.translator() else {
                    return send(&self.out, &reply_error("translation_unavailable", "no translation provider is configured in KikuCaption")).await;
                };
                if !self.translate_rate.take(1.0) {
                    return send(&self.out, &reply_error("rate_limited", "too many translation requests")).await;
                }
                let Ok(permit) = self.translations.clone().try_acquire_owned() else {
                    return send(&self.out, &reply_error("busy", "too many translation requests in flight")).await;
                };
                let out = self.out.clone();
                let cancel = self.shared.cancel.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    tokio::select! {
                        cues = translator.translate_cues(&cues, &context, &source_language, &target_language) => {
                            send(&out, &ServerMessage::Translated { req_id, cues }).await;
                        }
                        _ = cancel.cancelled() => {}
                        _ = out.closed() => {}
                    }
                });
            }
        }
    }

    async fn start_audio(&mut self, language: &str, target: Option<String>, translate: bool) -> Result<(), ServerMessage> {
        if self.audio.as_ref().is_some_and(|a| !a.tx.is_closed()) {
            return Err(ServerMessage::error("audio_busy", "an audio session is already running on this connection"));
        }
        self.audio = None;
        if let Some(reason) = self.shared.backend.audio_unavailable() {
            return Err(ServerMessage::error("audio_unavailable", reason));
        }
        let translator = if translate {
            match (self.shared.backend.translator(), &target) {
                (Some(t), Some(_)) => Some(t),
                (None, _) => return Err(ServerMessage::error("translation_unavailable", "no translation provider is configured in KikuCaption")),
                (_, None) => return Err(ServerMessage::error("bad_language", "translate needs target_language")),
            }
        } else {
            None
        };
        let stop = CancellationToken::new();
        let reason: StopReason = Arc::default();
        {
            let mut slot = self.shared.audio.lock().unwrap_or_else(|p| p.into_inner());
            if slot.is_some() {
                return Err(ServerMessage::error("audio_busy", "another tab is already being captioned"));
            }
            *slot = Some(AudioSlot { conn: self.conn, stop: stop.clone(), reason: reason.clone() });
        }
        let mine = reason.clone();
        let release = |shared: &Shared| release_slot(shared, &mine);
        let start = match self.shared.backend.start_captions(language).await {
            Ok(s) => s,
            Err(e) => {
                release(&self.shared);
                return Err(ServerMessage::error(&e.code, e.message));
            }
        };
        let (tx, rx) = mpsc::channel(AUDIO_QUEUE);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let running = match start.engine.start(rx, &start.language, ev_tx).await {
            Ok(r) => r,
            Err(e) => {
                release(&self.shared);
                return Err(ServerMessage::error(&e.code, e.message));
            }
        };
        if stop.is_cancelled() {
            // A meeting started while the model was loading.
            running.stop().await;
            release(&self.shared);
            let reason = reason.lock().map(|r| r.clone()).unwrap_or_default();
            return Err(ServerMessage::error("audio_unavailable", reason));
        }
        tracing::info!(conn = self.conn, language = %start.language, translate, "browser bridge: audio session started");
        send(&self.out, &ServerMessage::AudioStarted { language: start.language.clone(), mode: self.mode.clone() }).await;
        let limits = &self.shared.limits;
        let rate = f64::from(SAMPLE_RATE) * limits.audio_rate_factor;
        let burst = f64::from(SAMPLE_RATE) * limits.audio_burst.as_secs_f64();
        self.audio = Some(AudioInput { tx, bucket: TokenBucket::new(rate, burst), rate_warned: false });
        let shared = self.shared.clone();
        let mine = reason.clone();
        let params = SessionParams {
            running,
            events: ev_rx,
            out: self.out.clone(),
            stop: stop.clone(),
            reason,
            translator,
            target,
            lease: start.lease,
        };
        self.sessions.retain(|t| !t.is_finished());
        self.sessions.push(tokio::spawn(async move {
            session::run(params).await;
            release_slot(&shared, &mine);
        }));
        Ok(())
    }

    fn stop_audio(&mut self, reason: &str) {
        // Closing the input ends the engine's source; the slot's token stops the forwarder.
        self.audio = None;
        stop_audio_slot(&self.shared, Some(self.conn), reason);
    }

    /// `Some(close code)` when the connection must close.
    fn audio_frame(&mut self, bytes: &[u8]) -> Option<u16> {
        let limits = &self.shared.limits;
        let samples = match decode_pcm(bytes, limits) {
            Ok(s) => s,
            Err(e) => {
                send_lossy(&self.out, &ServerMessage::error(e.code, e.message));
                return (e.code == "too_large").then_some(close::TOO_LARGE);
            }
        };
        let Some(audio) = self.audio.as_mut() else {
            send_lossy(&self.out, &ServerMessage::error("no_audio_session", "send start_audio first"));
            return None;
        };
        if samples.is_empty() {
            return None;
        }
        let n = samples.len() as u64;
        if !audio.bucket.take(n as f64) {
            self.dropped_samples += n;
            if !audio.rate_warned {
                audio.rate_warned = true;
                send_lossy(&self.out, &ServerMessage::error("audio_rate", "audio arrives faster than real time; frames dropped"));
            }
            return None;
        }
        match audio.tx.try_send(Ok(Arc::from(samples))) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => self.dropped_samples += n,
            Err(mpsc::error::TrySendError::Closed(_)) => {
                self.dropped_samples += n;
                self.audio = None;
            }
        }
        None
    }

    async fn end(&mut self) {
        self.stop_audio("disconnected");
        for task in self.sessions.drain(..) {
            let _ = tokio::time::timeout(Duration::from_secs(20), task).await;
        }
    }
}
