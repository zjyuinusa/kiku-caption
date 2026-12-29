//! Who may talk to the bridge.
//!
//! Any web page can open `ws://127.0.0.1:<port>`, so the handshake requires all of:
//!
//! * `Host` is `127.0.0.1:<port>` or `localhost:<port>` (DNS rebinding sends another host name);
//! * `Origin` is `chrome-extension://<id>` with an ID on the allow list (browsers set `Origin`
//!   themselves; a web page cannot claim an extension origin);
//! * the first message is `hello` with the pairing token shown in the app (a local program can
//!   forge any header, but it does not know the token).
//!
//! Failures are counted; too many in a minute and new connections are dropped for the rest of
//! the window.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Crockford base32 (no I, L, O, U): easy to read aloud and to type.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A new pairing token: 20 random base32 characters (100 bits) in groups of four.
pub fn generate_token() -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    let chars: Vec<char> = (0..20).map(|_| ALPHABET[rng.random_range(0..32)] as char).collect();
    chars.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}

/// The comparable form of a token: separators and spaces dropped, upper case, and the letters a
/// person may type for digits (O → 0, I/L → 1).
pub fn normalize_token(token: &str) -> String {
    token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

/// Constant-time comparison of normalized tokens. An empty expected token never matches.
pub fn token_matches(expected: &str, given: &str) -> bool {
    let (a, b) = (normalize_token(expected), normalize_token(given));
    if a.len() < 16 || a.len() != b.len() {
        return false;
    }
    a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A Chromium extension ID: 32 characters `a`–`p`.
pub fn valid_extension_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// The extension ID of an `Origin` header value, when it is an extension origin.
pub fn extension_id_from_origin(origin: &str) -> Option<&str> {
    let id = origin.strip_prefix("chrome-extension://")?.trim_end_matches('/');
    valid_extension_id(id).then_some(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginError {
    Missing,
    NotExtension,
    NotAllowed,
}

/// Checks `Origin` against the allow list and returns the extension ID.
pub fn check_origin<'a>(origin: Option<&'a str>, allowed: &[String]) -> Result<&'a str, OriginError> {
    let origin = origin.ok_or(OriginError::Missing)?;
    let id = extension_id_from_origin(origin).ok_or(OriginError::NotExtension)?;
    if allowed.iter().any(|a| a == id) { Ok(id) } else { Err(OriginError::NotAllowed) }
}

/// `Host` must name the loopback listener itself.
pub fn host_allowed(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else { return false };
    let host = host.trim().to_ascii_lowercase();
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

/// Extension IDs from free text (settings field, command line): one per line or separated by
/// commas/spaces; anything that is not an ID is returned in `rejected`.
pub fn parse_extension_ids(text: &str) -> (Vec<String>, Vec<String>) {
    let mut ids = Vec::new();
    let mut rejected = Vec::new();
    for part in text.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()) {
        let part = part.trim().trim_start_matches("chrome-extension://").trim_end_matches('/').to_ascii_lowercase();
        if valid_extension_id(&part) {
            if !ids.contains(&part) {
                ids.push(part);
            }
        } else {
            rejected.push(part);
        }
    }
    (ids, rejected)
}

/// Sliding-window failure counter shared by all connections.
pub struct FailureLimiter {
    max: usize,
    window: Duration,
    events: Mutex<VecDeque<Instant>>,
}

impl FailureLimiter {
    pub fn new(max: usize, window: Duration) -> Self {
        Self { max: max.max(1), window, events: Mutex::new(VecDeque::new()) }
    }

    fn prune(&self, events: &mut VecDeque<Instant>, now: Instant) {
        while events.front().is_some_and(|t| now.duration_since(*t) > self.window) {
            events.pop_front();
        }
    }

    /// False while the failure budget of the current window is used up.
    pub fn allows(&self) -> bool {
        let mut events = self.events.lock().unwrap_or_else(|p| p.into_inner());
        self.prune(&mut events, Instant::now());
        events.len() < self.max
    }

    pub fn record(&self) {
        let now = Instant::now();
        let mut events = self.events.lock().unwrap_or_else(|p| p.into_inner());
        self.prune(&mut events, now);
        events.push_back(now);
    }
}

/// Token bucket: `rate` units per second, at most `burst` saved up.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    pub fn new(rate: f64, burst: f64) -> Self {
        Self { rate, burst, tokens: burst, last: Instant::now() }
    }

    pub fn take(&mut self, n: f64) -> bool {
        self.take_at(n, Instant::now())
    }

    pub fn take_at(&mut self, n: f64, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        if self.tokens >= n {
            self.tokens -= n;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_grouped_and_compare_leniently() {
        let a = generate_token();
        let b = generate_token();
        assert_ne!(a, b);
        assert_eq!(a.len(), 24);
        assert_eq!(a.matches('-').count(), 4);
        assert!(token_matches(&a, &a));
        assert!(token_matches(&a, &a.to_lowercase().replace('-', " ")));
        assert!(!token_matches(&a, &b));
        assert!(!token_matches(&a, ""));
        assert!(!token_matches("", ""), "an unset token never matches");
        assert!(!token_matches("SHORT", "SHORT"), "too short to be a pairing token");
        assert!(token_matches("0123-4567-89AB-CDEF-1111", "o123-4567-89ab-cdef-ilLI"));
    }

    #[test]
    fn origin_must_be_an_allowed_extension() {
        let allowed = vec!["hkecogglihmaongcojejjckbpjaembog".to_string()];
        assert_eq!(check_origin(Some("chrome-extension://hkecogglihmaongcojejjckbpjaembog"), &allowed), Ok("hkecogglihmaongcojejjckbpjaembog"));
        assert!(check_origin(Some("chrome-extension://hkecogglihmaongcojejjckbpjaembog/"), &allowed).is_ok());
        assert_eq!(check_origin(None, &allowed), Err(OriginError::Missing));
        assert_eq!(check_origin(Some("https://www.youtube.com"), &allowed), Err(OriginError::NotExtension));
        assert_eq!(check_origin(Some("null"), &allowed), Err(OriginError::NotExtension));
        assert_eq!(check_origin(Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"), &allowed), Err(OriginError::NotAllowed));
        assert_eq!(check_origin(Some("chrome-extension://zzzz"), &allowed), Err(OriginError::NotExtension));
        assert_eq!(check_origin(Some("moz-extension://hkecogglihmaongcojejjckbpjaembog"), &allowed), Err(OriginError::NotExtension));
        assert_eq!(check_origin(Some("chrome-extension://hkecogglihmaongcojejjckbpjaembog"), &[]), Err(OriginError::NotAllowed));
    }

    #[test]
    fn host_must_be_the_loopback_listener() {
        assert!(host_allowed(Some("127.0.0.1:47631"), 47631));
        assert!(host_allowed(Some("localhost:47631"), 47631));
        assert!(!host_allowed(Some("127.0.0.1:1"), 47631));
        assert!(!host_allowed(Some("evil.example:47631"), 47631));
        assert!(!host_allowed(None, 47631));
    }

    #[test]
    fn parses_extension_id_lists() {
        let (ids, bad) = parse_extension_ids(
            "hkecogglihmaongcojejjckbpjaembog, chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/\nHKECOGGLIHMAONGCOJEJJCKBPJAEMBOG nope",
        );
        assert_eq!(ids, ["hkecogglihmaongcojejjckbpjaembog", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]);
        assert_eq!(bad, ["nope"]);
    }

    #[test]
    fn failure_limiter_and_bucket() {
        let l = FailureLimiter::new(2, Duration::from_secs(60));
        assert!(l.allows());
        l.record();
        assert!(l.allows());
        l.record();
        assert!(!l.allows());
        let l = FailureLimiter::new(1, Duration::from_millis(1));
        l.record();
        std::thread::sleep(Duration::from_millis(5));
        assert!(l.allows(), "old failures expire");

        let t0 = Instant::now();
        let mut b = TokenBucket { rate: 10.0, burst: 20.0, tokens: 20.0, last: t0 };
        assert!(b.take_at(20.0, t0));
        assert!(!b.take_at(1.0, t0));
        assert!(b.take_at(10.0, t0 + Duration::from_secs(1)));
        assert!(!b.take_at(30.0, t0 + Duration::from_secs(100)), "burst caps the savings");
    }
}
