//! The browser extension's connection to KikuCaption: a WebSocket server on `127.0.0.1` that the
//! desktop app (Settings → 浏览器插件连接, off by default) and `kiku-cli serve` both run.
//!
//! * Tab audio (16 kHz mono s16le binary frames) goes through the host's own [`kiku_speech::CaptionEngine`]
//!   (local model or cloud API, whatever the host configured) and partial/final captions come back.
//! * Caption lines from a video site are translated with the host's own translator; keys and
//!   provider settings never leave the host.
//! * Only an allowed `chrome-extension://` origin with the pairing token gets in ([`auth`]).
//!
//! Nothing is stored: captions only travel back over the connection. The protocol is in
//! `docs/BrowserExtension.md`.

pub mod auth;
pub mod backend;
pub mod protocol;
pub mod server;
mod session;
pub mod translate;

pub use auth::{generate_token, parse_extension_ids, valid_extension_id};
pub use backend::{BackendInfo, BridgeBackend, BridgeError, CaptionStart};
pub use protocol::{Limits, DEFAULT_PORT, EXTENSION_ID, PROTOCOL_VERSION};
pub use server::{start, BridgeConfig, BridgeHandle, BridgeStatus};
pub use translate::TranslatorHandle;
