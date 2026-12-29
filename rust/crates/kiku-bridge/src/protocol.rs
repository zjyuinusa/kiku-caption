//! Wire format (see `docs/BrowserExtension.md`). Text frames are JSON objects tagged by `type`;
//! binary frames are raw PCM (16 kHz, mono, signed 16-bit little-endian) for the running audio
//! session. Nothing here carries key material: the server never sends provider settings.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Bumped on any incompatible change. `hello` with another version is refused.
pub const PROTOCOL_VERSION: u32 = 1;

/// Default TCP port on 127.0.0.1. Configurable in the app settings and with `kiku-cli serve --port`.
pub const DEFAULT_PORT: u16 = 47631;

/// ID of the extension in `KikuCaption/browser-extension` (its manifest pins the public `key`, so
/// an unpacked install gets this ID on every machine). Allowed unless the user removes it.
pub const EXTENSION_ID: &str = "hkecogglihmaongcojejjckbpjaembog";

/// Sample rate of binary frames.
pub const SAMPLE_RATE: u32 = 16_000;

/// Size, rate and time limits. Defaults are generous for one browser and strict for anything else.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// Largest accepted text frame (JSON). Larger frames close the connection.
    pub max_text_bytes: usize,
    /// Largest accepted binary frame (PCM). 64 KiB is 2 s of audio; the extension sends ~100 ms.
    pub max_binary_bytes: usize,
    /// Open connections at the same time (authenticated or not).
    pub max_connections: usize,
    /// Time allowed for the TCP + WebSocket handshake and for the `hello` message.
    pub hello_timeout: Duration,
    /// Failed handshakes / hellos in [`Self::failure_window`] before new connections are dropped.
    pub max_auth_failures: usize,
    pub failure_window: Duration,
    /// `translate`: cues per request, characters per cue, context lines per request.
    pub max_cues: usize,
    pub max_cue_chars: usize,
    pub max_context: usize,
    /// `translate` requests running at once per connection, and per minute per connection.
    pub max_translate_inflight: usize,
    pub translate_per_minute: usize,
    /// Audio may arrive at most this much faster than real time (token bucket)...
    pub audio_rate_factor: f64,
    /// ...with this much audio as burst allowance.
    pub audio_burst: Duration,
    /// Any message per second per connection (control + binary).
    pub messages_per_second: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_text_bytes: 64 * 1024,
            max_binary_bytes: 64 * 1024,
            max_connections: 4,
            hello_timeout: Duration::from_secs(5),
            max_auth_failures: 10,
            failure_window: Duration::from_secs(60),
            max_cues: 64,
            max_cue_chars: 1_000,
            max_context: 8,
            max_translate_inflight: 2,
            translate_per_minute: 60,
            audio_rate_factor: 1.5,
            audio_burst: Duration::from_secs(10),
            messages_per_second: 200,
        }
    }
}

/// Close codes (application range 4000–4999).
pub mod close {
    pub const UNAUTHORIZED: u16 = 4401;
    pub const PROTOCOL: u16 = 4400;
    pub const TOO_LARGE: u16 = 4413;
    pub const RATE_LIMITED: u16 = 4429;
    pub const REVOKED: u16 = 4403;
    pub const SHUTDOWN: u16 = 4503;
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Must be the first message. `token` is the pairing token shown by the app.
    Hello {
        protocol: u32,
        token: String,
        #[serde(default)]
        client: String,
    },
    /// Starts captioning the binary frames that follow. `language`: recognition language (`ja`,
    /// `en`, `zh`, or `auto` in API mode). `translate`: translate finals into `target_language`.
    StartAudio {
        language: String,
        #[serde(default)]
        target_language: Option<String>,
        #[serde(default)]
        translate: bool,
    },
    StopAudio {},
    /// Translates caption lines (site captions). `context`: preceding lines, sent for context only.
    Translate {
        req_id: u64,
        source_language: String,
        target_language: String,
        cues: Vec<CueIn>,
        #[serde(default)]
        context: Vec<String>,
    },
    Ping {
        #[serde(default)]
        t: Option<f64>,
    },
    Status {},
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct CueIn {
    pub id: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CueOut {
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioAvailability {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Welcome {
        protocol: u32,
        server: String,
        /// Caption engine of the server: `local` or `api`.
        mode: String,
        /// Recognition languages `start_audio` accepts.
        languages: Vec<String>,
        audio: AudioAvailability,
        /// Whether `translate` and `start_audio.translate` can work (a translation provider is
        /// configured). Which provider is not disclosed.
        translation: bool,
    },
    AudioStarted {
        language: String,
        mode: String,
    },
    /// The open caption. `text` is the provisional tail, `stable` the confirmed part not yet final.
    Partial {
        text: String,
        stable: String,
    },
    Final {
        seq: u64,
        text: String,
        /// Seconds since the first audio frame of the session.
        start: f64,
        end: f64,
        language: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        speaker: Option<String>,
    },
    Translation {
        seq: u64,
        text: String,
    },
    TranslationFailed {
        seq: u64,
        code: String,
    },
    SegmentFailed {
        start: f64,
        end: f64,
        code: String,
    },
    AudioStopped {
        reason: String,
    },
    Translated {
        req_id: u64,
        cues: Vec<CueOut>,
    },
    Pong {
        #[serde(skip_serializing_if = "Option::is_none")]
        t: Option<f64>,
    },
    Status {
        audio_active: bool,
        audio: AudioAvailability,
        translation: bool,
        dropped_audio_seconds: f64,
    },
    Error {
        code: String,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        req_id: Option<u64>,
    },
}

impl ServerMessage {
    pub fn error(code: &str, message: impl Into<String>) -> Self {
        Self::Error { code: code.into(), message: message.into(), req_id: None }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| r#"{"type":"error","code":"internal","message":"serialize"}"#.into())
    }
}

/// Why a client message was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolError {
    pub code: &'static str,
    pub message: String,
}

impl ProtocolError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

/// Parses and validates one text frame against `limits`.
pub fn parse_client(text: &str, limits: &Limits) -> Result<ClientMessage, ProtocolError> {
    if text.len() > limits.max_text_bytes {
        return Err(ProtocolError::new("too_large", "message too large"));
    }
    let msg: ClientMessage =
        serde_json::from_str(text).map_err(|e| ProtocolError::new("bad_message", format!("invalid message: {}", short(&e.to_string()))))?;
    match &msg {
        ClientMessage::Hello { token, client, .. } => {
            if token.len() > 128 || client.len() > 128 {
                return Err(ProtocolError::new("bad_message", "hello fields too long"));
            }
        }
        ClientMessage::StartAudio { language, target_language, .. } => {
            if !valid_language(language) || target_language.as_deref().is_some_and(|t| !valid_language(t)) {
                return Err(ProtocolError::new("bad_language", "invalid language code"));
            }
        }
        ClientMessage::Translate { source_language, target_language, cues, context, .. } => {
            if !valid_language(source_language) || !valid_language(target_language) {
                return Err(ProtocolError::new("bad_language", "invalid language code"));
            }
            if cues.is_empty() || cues.len() > limits.max_cues {
                return Err(ProtocolError::new("too_many_cues", format!("1..={} cues per request", limits.max_cues)));
            }
            if context.len() > limits.max_context {
                return Err(ProtocolError::new("too_many_cues", format!("at most {} context lines", limits.max_context)));
            }
            let long = |s: &str| s.chars().count() > limits.max_cue_chars;
            if cues.iter().any(|c| long(&c.text)) || context.iter().any(|c| long(c)) {
                return Err(ProtocolError::new("cue_too_long", format!("at most {} characters per cue", limits.max_cue_chars)));
            }
        }
        _ => {}
    }
    Ok(msg)
}

/// BCP-47-ish: letters, digits and `-`, 1–16 chars (`ja`, `zh-Hans`, `auto`).
pub fn valid_language(code: &str) -> bool {
    !code.is_empty() && code.len() <= 16 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Decodes a binary frame into samples. The length must be even and within the limit.
pub fn decode_pcm(bytes: &[u8], limits: &Limits) -> Result<Vec<i16>, ProtocolError> {
    if bytes.len() > limits.max_binary_bytes {
        return Err(ProtocolError::new("too_large", "audio frame too large"));
    }
    if !bytes.len().is_multiple_of(2) {
        return Err(ProtocolError::new("bad_audio", "audio frame length must be even (s16le)"));
    }
    Ok(bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect())
}

fn short(s: &str) -> String {
    s.chars().take(160).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_client_message() {
        let l = Limits::default();
        assert_eq!(
            parse_client(r#"{"type":"hello","protocol":1,"token":"T"}"#, &l).unwrap(),
            ClientMessage::Hello { protocol: 1, token: "T".into(), client: String::new() }
        );
        assert_eq!(
            parse_client(r#"{"type":"start_audio","language":"ja","target_language":"zh","translate":true}"#, &l).unwrap(),
            ClientMessage::StartAudio { language: "ja".into(), target_language: Some("zh".into()), translate: true }
        );
        assert_eq!(parse_client(r#"{"type":"stop_audio"}"#, &l).unwrap(), ClientMessage::StopAudio {});
        assert_eq!(parse_client(r#"{"type":"ping","t":1.5}"#, &l).unwrap(), ClientMessage::Ping { t: Some(1.5) });
        let t = parse_client(
            r#"{"type":"translate","req_id":7,"source_language":"en","target_language":"zh-Hans","cues":[{"id":1,"text":"Hi"}],"context":["Before"]}"#,
            &l,
        )
        .unwrap();
        assert!(matches!(t, ClientMessage::Translate { req_id: 7, ref cues, ref context, .. } if cues.len() == 1 && context.len() == 1));
    }

    #[test]
    fn rejects_bad_messages() {
        let l = Limits::default();
        assert_eq!(parse_client("not json", &l).unwrap_err().code, "bad_message");
        assert_eq!(parse_client(r#"{"type":"format_disk"}"#, &l).unwrap_err().code, "bad_message");
        assert_eq!(parse_client(r#"{"type":"start_audio","language":"ja\"; rm"}"#, &l).unwrap_err().code, "bad_language");
        assert_eq!(
            parse_client(r#"{"type":"translate","req_id":1,"source_language":"en","target_language":"ja","cues":[]}"#, &l).unwrap_err().code,
            "too_many_cues"
        );
        let long = "あ".repeat(1_001);
        let msg = format!(r#"{{"type":"translate","req_id":1,"source_language":"en","target_language":"ja","cues":[{{"id":1,"text":"{long}"}}]}}"#);
        assert_eq!(parse_client(&msg, &l).unwrap_err().code, "cue_too_long");
        let big = format!(r#"{{"type":"ping","pad":"{}"}}"#, "x".repeat(70_000));
        assert_eq!(parse_client(&big, &l).unwrap_err().code, "too_large");
        let token = "x".repeat(200);
        assert_eq!(parse_client(&format!(r#"{{"type":"hello","protocol":1,"token":"{token}"}}"#), &l).unwrap_err().code, "bad_message");
    }

    #[test]
    fn decodes_little_endian_pcm_and_checks_framing() {
        let l = Limits::default();
        assert_eq!(decode_pcm(&[0x01, 0x00, 0xff, 0xff, 0x00, 0x80], &l).unwrap(), vec![1, -1, i16::MIN]);
        assert_eq!(decode_pcm(&[1, 2, 3], &l).unwrap_err().code, "bad_audio");
        assert_eq!(decode_pcm(&vec![0; 64 * 1024 + 2], &l).unwrap_err().code, "too_large");
        assert!(decode_pcm(&[], &l).unwrap().is_empty());
    }

    #[test]
    fn server_messages_are_tagged_snake_case() {
        let json = ServerMessage::Final { seq: 3, text: "a".into(), start: 1.0, end: 2.0, language: "ja".into(), speaker: None }.to_json();
        assert_eq!(json, r#"{"type":"final","seq":3,"text":"a","start":1.0,"end":2.0,"language":"ja"}"#);
        assert_eq!(ServerMessage::error("x", "y").to_json(), r#"{"type":"error","code":"x","message":"y"}"#);
    }
}
