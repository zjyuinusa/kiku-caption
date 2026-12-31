//! Recording outcome for the UI: usable-file checks, a small sidecar, and the lasting alert.

use kiku_recording::{mp4, recording_file_usable, FailureReason, RecordingResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const STATUS_FILE: &str = "recording-status.json";

/// Event payload for a recording that stopped or produced nothing. Strings stay in the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingAlert {
    pub session_id: String,
    /// `stopped` (during the meeting), `failed`, or `partial`.
    pub kind: String,
    pub reason: String,
    pub from_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStatus {
    pub complete: bool,
    pub playable: bool,
    pub incomplete: bool,
    pub failed: bool,
    pub from_ms: u64,
    pub reason: String,
}

impl RecordingStatus {
    pub fn from_result(result: &RecordingResult, from_ms: u64, unexpected: bool) -> Self {
        let playable = result.is_playable;
        let complete = result.is_complete;
        let failed = !playable;
        let incomplete = playable && !complete;
        let _ = unexpected;
        let reason = result.failure_reason.unwrap_or(FailureReason::Unknown).as_str().to_string();
        Self {
            complete,
            playable,
            incomplete,
            failed,
            from_ms,
            reason: if complete { String::new() } else { reason },
        }
    }
}

pub fn status_path(meeting_dir: &Path) -> PathBuf {
    meeting_dir.join(STATUS_FILE)
}

pub fn save_status(meeting_dir: &Path, status: &RecordingStatus) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(status).unwrap_or_else(|_| "{}".into());
    kiku_storage::write_atomic(&status_path(meeting_dir), &json)
}

pub fn load_status(meeting_dir: &Path) -> Option<RecordingStatus> {
    let text = std::fs::read_to_string(status_path(meeting_dir)).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// History / playback / minutes: a recording counts only when the file exists and is not empty.
pub fn has_usable_recording(path: Option<&str>) -> bool {
    path.map(str::trim)
        .filter(|p| !p.is_empty())
        .is_some_and(|p| recording_file_usable(Path::new(p)))
}

/// After a meeting: drop a 0-byte `meeting.mp4` from the failed run. Never delete a file with content.
pub fn remove_empty_recording(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() && m.len() == 0 => std::fs::remove_file(path).is_ok(),
        _ => false,
    }
}

pub fn inspect_playable(path: &Path) -> bool {
    recording_file_usable(path) && mp4::inspect(path).is_some_and(|i| i.is_playable())
}

pub fn alert(session_id: &str, kind: &str, reason: FailureReason, from_ms: u64) -> RecordingAlert {
    RecordingAlert {
        session_id: session_id.to_string(),
        kind: kind.into(),
        reason: reason.as_str().into(),
        from_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_missing_files_are_not_usable() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_usable_recording(None));
        assert!(!has_usable_recording(Some("  ")));
        let missing = dir.path().join("gone.mp4");
        assert!(!has_usable_recording(Some(&missing.display().to_string())));
        let empty = dir.path().join("meeting.mp4");
        std::fs::write(&empty, b"").unwrap();
        assert!(!has_usable_recording(Some(&empty.display().to_string())));
        std::fs::write(&empty, b"x").unwrap();
        assert!(has_usable_recording(Some(&empty.display().to_string())));
    }

    #[test]
    fn only_a_zero_byte_file_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("meeting.mp4");
        std::fs::write(&empty, b"").unwrap();
        assert!(remove_empty_recording(&empty));
        assert!(!empty.exists());
        let kept = dir.path().join("kept.mp4");
        std::fs::write(&kept, b"data").unwrap();
        assert!(!remove_empty_recording(&kept));
        assert_eq!(std::fs::read(&kept).unwrap(), b"data");
    }

    #[test]
    fn sidecar_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let status = RecordingStatus {
            complete: false,
            playable: true,
            incomplete: true,
            failed: false,
            from_ms: 12_000,
            reason: "window_closed".into(),
        };
        save_status(dir.path(), &status).unwrap();
        let loaded = load_status(dir.path()).unwrap();
        assert!(loaded.incomplete && loaded.playable && !loaded.failed);
        assert_eq!(loaded.from_ms, 12_000);
    }
}
