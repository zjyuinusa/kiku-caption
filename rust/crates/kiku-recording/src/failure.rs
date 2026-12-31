//! Classify why FFmpeg stopped, keep a bounded stderr tail, and decide whether a recording file
//! is usable. Classification never logs window titles or other private capture targets.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// How many trailing FFmpeg stderr lines to keep for classification and a WARN log.
pub const STDERR_TAIL_LINES: usize = 40;

/// Why a recording ended or produced nothing. Codes are stable for the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureReason {
    /// Screen cannot be captured: remote desktop minimised/disconnected, or the screen is locked.
    CaptureDenied,
    /// The target window was closed or could not be found.
    WindowClosed,
    /// The disk is full.
    DiskFull,
    /// FFmpeg ended, but the stderr did not match a known cause.
    Unknown,
}

impl FailureReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CaptureDenied => "capture_denied",
            Self::WindowClosed => "window_closed",
            Self::DiskFull => "disk_full",
            Self::Unknown => "unknown",
        }
    }
}

/// A cheap check: the file exists and is not empty. Does not parse the MP4.
pub fn recording_file_usable(path: &Path) -> bool {
    std::fs::metadata(path).map(|m| m.is_file() && m.len() > 0).unwrap_or(false)
}

/// Shared ring of the last [`STDERR_TAIL_LINES`] FFmpeg stderr lines.
#[derive(Clone, Default)]
pub struct StderrTail {
    inner: Arc<Mutex<VecDeque<String>>>,
    /// Kept apart from the ring, so later lines cannot push the cause out.
    capture_lost: Arc<Mutex<Option<FailureReason>>>,
}

impl StderrTail {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, line: String) {
        if capture_failed(&line) {
            let mut lost = self.capture_lost.lock().unwrap_or_else(|p| p.into_inner());
            lost.get_or_insert_with(|| classify_stderr(std::slice::from_ref(&line)));
        }
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if g.len() == STDERR_TAIL_LINES {
            g.pop_front();
        }
        g.push_back(line);
    }

    pub fn lines(&self) -> Vec<String> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect()
    }

    /// The picture has ended. FFmpeg itself keeps running while audio still arrives, and then
    /// exits with code 0, so neither the process nor its exit code shows this.
    pub fn capture_lost(&self) -> Option<FailureReason> {
        *self.capture_lost.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn classify(&self) -> FailureReason {
        self.capture_lost().unwrap_or_else(|| classify_stderr(&self.lines()))
    }
}

/// gdigrab gives up on the first frame it cannot capture.
fn capture_failed(line: &str) -> bool {
    line.to_ascii_lowercase().contains("failed to capture image")
}

/// Reads FFmpeg stderr (order does not matter) and picks a plain cause.
pub fn classify_stderr(lines: &[String]) -> FailureReason {
    let joined = lines.join("\n").to_ascii_lowercase();
    if joined.contains("no space left")
        || joined.contains("not enough space")
        || joined.contains("disk full")
        || joined.contains("error 112")
        || joined.contains("there is not enough space on the disk")
    {
        return FailureReason::DiskFull;
    }
    if joined.contains("can't find window")
        || joined.contains("could not find window")
        || joined.contains("failed to find window")
        || joined.contains("window not found")
        || joined.contains("cannot find window")
    {
        return FailureReason::WindowClosed;
    }
    // Win32 codes gdigrab reports once the window it was capturing is gone.
    if ["(error 6)", "(error 8)", "(error 1400)"]
        .iter()
        .any(|code| joined.contains(&format!("failed to capture image {code}")))
    {
        return FailureReason::WindowClosed;
    }
    if joined.contains("failed to capture")
        || joined.contains("access is denied")
        || joined.contains("access denied")
    {
        return FailureReason::CaptureDenied;
    }
    FailureReason::Unknown
}

/// Stderr text safe to put in a WARN line: drop anything that looks like a window title or path.
pub fn sanitized_stderr_for_log(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| sanitize_line(line))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" | ")
}

fn sanitize_line(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    if lower.contains("title=") || lower.contains("find window") {
        return "[ffmpeg window target omitted]".into();
    }
    // Drop quoted segments; FFmpeg often quotes the capture target.
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' || c == '\'' {
            out.push_str("[…]");
            while let Some(n) = chars.next() {
                if n == c {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn classifies_gdigrab_access_denied() {
        let l = lines("[gdigrab @ 000] Failed to capture image (error 5)");
        assert_eq!(classify_stderr(&l), FailureReason::CaptureDenied);
    }

    #[test]
    fn classifies_missing_window_without_needing_the_title() {
        let l = lines("Could not find window with title \"Secret Meeting Title\"");
        assert_eq!(classify_stderr(&l), FailureReason::WindowClosed);
        let logged = sanitized_stderr_for_log(&l);
        assert!(!logged.contains("Secret Meeting Title"), "{logged}");
    }

    #[test]
    fn real_missing_window_message_is_known_and_its_title_is_not_logged() {
        // The apostrophe in "Can't" must not shift which part counts as quoted.
        let l = lines("[in#0 @ 000] Can't find window 'Secret Meeting Title', aborting.");
        assert_eq!(classify_stderr(&l), FailureReason::WindowClosed);
        assert!(!sanitized_stderr_for_log(&l).contains("Secret"));
    }

    #[test]
    fn a_window_closed_while_recording_is_not_reported_as_access_denied() {
        let l = lines("[in#0/gdigrab @ 000] Failed to capture image (error 8)");
        assert_eq!(classify_stderr(&l), FailureReason::WindowClosed);
    }

    #[test]
    fn a_lost_picture_is_remembered_after_the_tail_moves_on() {
        let tail = StderrTail::new();
        assert_eq!(tail.capture_lost(), None);
        tail.push("[gdigrab @ 000] Failed to capture image (error 5)".into());
        for i in 0..(STDERR_TAIL_LINES + 5) {
            tail.push(format!("line {i}"));
        }
        assert_eq!(tail.capture_lost(), Some(FailureReason::CaptureDenied));
        assert_eq!(tail.classify(), FailureReason::CaptureDenied);
    }

    #[test]
    fn classifies_disk_full() {
        assert_eq!(classify_stderr(&lines("No space left on device")), FailureReason::DiskFull);
        assert_eq!(classify_stderr(&lines("av_interleaved_write_frame(): error 112")), FailureReason::DiskFull);
    }

    #[test]
    fn unknown_when_nothing_matches() {
        assert_eq!(classify_stderr(&lines("encoder stopped")), FailureReason::Unknown);
        assert_eq!(classify_stderr(&[]), FailureReason::Unknown);
    }

    #[test]
    fn tail_keeps_only_the_last_lines() {
        let tail = StderrTail::new();
        for i in 0..(STDERR_TAIL_LINES + 5) {
            tail.push(format!("line {i}"));
        }
        let kept = tail.lines();
        assert_eq!(kept.len(), STDERR_TAIL_LINES);
        assert_eq!(kept.first().map(String::as_str), Some("line 5"));
        let last = format!("line {}", STDERR_TAIL_LINES + 4);
        assert_eq!(kept.last().map(String::as_str), Some(last.as_str()));
    }

    #[test]
    fn usable_file_must_exist_and_not_be_empty() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone.mp4");
        assert!(!recording_file_usable(&missing));
        let empty = dir.path().join("empty.mp4");
        std::fs::write(&empty, b"").unwrap();
        assert!(!recording_file_usable(&empty));
        let some = dir.path().join("some.mp4");
        std::fs::write(&some, b"x").unwrap();
        assert!(recording_file_usable(&some));
    }
}
