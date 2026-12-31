//! ScreenRecorder against a fake FFmpeg: exits at once, exits later, writes nothing, writes a
//! partial file, or stops normally. Does not capture the screen or the microphone.

#![cfg(windows)]

use kiku_recording::{mp4, CaptureTargetType, FailureReason, RecordingAudio, RecordingOptions, ScreenRecorder};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const FAKE_SRC: &str = r##"
use std::fs::OpenOptions;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let output = args.last().map(PathBuf::from);
    let mode = output
        .as_ref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .unwrap_or("ok")
        .to_string();
    if let Some(pipe) = args.iter().find(|a| a.contains(r"\\.\pipe\")) {
        let _ = OpenOptions::new().read(true).open(pipe);
    }
    match mode.as_str() {
        "exit_now" => {
            eprintln!("[gdigrab @ 000] Failed to capture image (error 5)");
            std::process::exit(1);
        }
        "exit_later" => {
            std::thread::sleep(Duration::from_millis(1200));
            eprintln!("[gdigrab @ 000] Failed to capture image (error 5)");
            std::process::exit(1);
        }
        "picture_lost" => {
            if let Some(path) = output {
                let _ = std::fs::write(&path, playable_mp4());
            }
            std::thread::sleep(Duration::from_millis(300));
            eprintln!("[in#0/gdigrab @ 000] Failed to capture image (error 8)");
            wait_for_quit();
            std::process::exit(0);
        }
        "write_nothing" => {
            wait_for_quit();
            std::process::exit(0);
        }
        "partial" => {
            if let Some(path) = output {
                let _ = std::fs::write(&path, b"partial-not-an-mp4");
            }
            wait_for_quit();
            std::process::exit(0);
        }
        "partial_playable" => {
            if let Some(path) = output {
                let _ = std::fs::write(&path, playable_mp4());
            }
            std::thread::sleep(Duration::from_millis(800));
            eprintln!("Could not find window with title \"Hidden Target\"");
            std::process::exit(1);
        }
        _ => {
            if let Some(path) = output {
                let _ = std::fs::write(&path, playable_mp4());
            }
            wait_for_quit();
            std::process::exit(0);
        }
    }
}

fn wait_for_quit() {
    let mut stdin = std::io::stdin();
    let mut buf = [0u8; 8];
    loop {
        match stdin.read(&mut buf) {
            Ok(0) => break,
            Ok(n) if buf[..n].contains(&b'q') => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

fn playable_mp4() -> Vec<u8> {
    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }
    fn header_v0(timescale: u32, duration: u32) -> Vec<u8> {
        let mut b = vec![0u8; 12];
        b.extend_from_slice(&timescale.to_be_bytes());
        b.extend_from_slice(&duration.to_be_bytes());
        b.extend_from_slice(&[0u8; 80]);
        b
    }
    fn trak() -> Vec<u8> {
        let mut hdlr = vec![0u8; 8];
        hdlr.extend_from_slice(b"vide");
        hdlr.extend_from_slice(&[0u8; 13]);
        let mdia = [bx(b"mdhd", &header_v0(1000, 1500)), bx(b"hdlr", &hdlr)].concat();
        bx(b"trak", &[bx(b"tkhd", &[0u8; 84]), bx(b"mdia", &mdia)].concat())
    }
    let mut moov_body = bx(b"mvhd", &header_v0(1000, 1500));
    moov_body.extend_from_slice(&trak());
    [
        bx(b"ftyp", b"isom\0\0\x02\0isomiso2avc1mp41"),
        bx(b"moov", &moov_body),
        bx(b"mdat", &[0xAB; 32]),
    ]
    .concat()
}
"##;

fn fake_ffmpeg() -> PathBuf {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let dir = std::env::temp_dir().join("kiku-fake-ffmpeg");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("fake_ffmpeg.rs");
        let exe = dir.join("ffmpeg.exe");
        std::fs::write(&src, FAKE_SRC).expect("write fake ffmpeg source");
        let status = Command::new("rustc")
            .args(["--edition", "2021", "-O", "-o"])
            .arg(&exe)
            .arg(&src)
            .status()
            .expect("run rustc for the fake FFmpeg");
        assert!(status.success(), "rustc failed to build the fake FFmpeg");
        exe
    })
    .clone()
}

fn options(dir: &Path, name: &str) -> RecordingOptions {
    let mut o = RecordingOptions::new(CaptureTargetType::Screen, dir.join(name), fake_ffmpeg());
    o.include_system_audio = true;
    o
}

fn audio() -> (tokio::sync::mpsc::Sender<kiku_audio::mixer::Chunk>, RecordingAudio) {
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    (tx, RecordingAudio::Mixed(rx))
}

fn wait_until_stopped(rec: &mut ScreenRecorder, limit: Duration) {
    let start = Instant::now();
    while rec.is_running() {
        if start.elapsed() > limit {
            panic!("fake FFmpeg still running after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn fake_ffmpeg_that_exits_at_once_is_noticed_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (_tx, audio) = audio();
    let mut rec = ScreenRecorder::start(options(dir.path(), "exit_now.mp4"), audio).expect("start");
    wait_until_stopped(&mut rec, Duration::from_secs(2));
    assert!(!rec.stop_requested());
    assert_eq!(rec.failure_reason(), FailureReason::CaptureDenied);
    let result = rec.stop();
    assert!(!result.is_complete);
    assert!(!result.is_playable);
    assert_eq!(result.file_size_bytes, 0);
    assert_eq!(result.failure_reason, Some(FailureReason::CaptureDenied));
}

#[test]
fn fake_ffmpeg_that_exits_later_is_noticed_within_two_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let (_tx, audio) = audio();
    let mut rec = ScreenRecorder::start(options(dir.path(), "exit_later.mp4"), audio).expect("start");
    assert!(rec.is_running());
    wait_until_stopped(&mut rec, Duration::from_secs(3));
    assert!(rec.elapsed() >= Duration::from_millis(1000));
    let result = rec.stop();
    assert!(!result.is_complete);
    assert_eq!(result.failure_reason, Some(FailureReason::CaptureDenied));
}

#[test]
fn fake_ffmpeg_that_writes_nothing_is_a_failed_recording() {
    let dir = tempfile::tempdir().unwrap();
    let (_tx, audio) = audio();
    let rec = ScreenRecorder::start(options(dir.path(), "write_nothing.mp4"), audio).expect("start");
    std::thread::sleep(Duration::from_millis(200));
    let result = rec.stop();
    assert!(!result.is_complete);
    assert!(!result.is_playable);
    assert_eq!(result.file_size_bytes, 0);
}

#[test]
fn fake_ffmpeg_partial_unplayable_file_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (_tx, audio) = audio();
    let rec = ScreenRecorder::start(options(dir.path(), "partial.mp4"), audio).expect("start");
    std::thread::sleep(Duration::from_millis(200));
    let path = dir.path().join("partial.mp4");
    let result = rec.stop();
    assert!(!result.is_complete);
    assert!(!result.is_playable);
    assert!(result.file_size_bytes > 0);
    assert!(path.is_file(), "a file with content must not be deleted by the recorder");
}

#[test]
fn fake_ffmpeg_partial_playable_file_is_incomplete_not_failed() {
    let dir = tempfile::tempdir().unwrap();
    let (_tx, audio) = audio();
    let mut rec = ScreenRecorder::start(options(dir.path(), "partial_playable.mp4"), audio).expect("start");
    wait_until_stopped(&mut rec, Duration::from_secs(3));
    assert_eq!(rec.failure_reason(), FailureReason::WindowClosed);
    let logged = kiku_recording::failure::sanitized_stderr_for_log(&rec.stderr_lines());
    assert!(!logged.contains("Hidden Target"), "{logged}");
    let path = dir.path().join("partial_playable.mp4");
    let result = rec.stop();
    assert!(!result.is_complete);
    assert!(result.is_playable, "{result:?}");
    assert!(mp4::inspect(&path).unwrap().is_playable());
}

/// What the real FFmpeg does when the window closes mid-meeting: it keeps muxing audio, then exits
/// with code 0 and a playable file.
#[test]
fn a_lost_picture_is_noticed_while_ffmpeg_keeps_running() {
    let dir = tempfile::tempdir().unwrap();
    let (_tx, audio) = audio();
    let mut rec = ScreenRecorder::start(options(dir.path(), "picture_lost.mp4"), audio).expect("start");
    let start = Instant::now();
    while rec.is_capturing() {
        assert!(start.elapsed() < Duration::from_secs(3), "the lost picture was not noticed");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(rec.is_running());
    assert_eq!(rec.failure_reason(), FailureReason::WindowClosed);
    let result = rec.stop();
    assert_eq!(result.exit_code, Some(0));
    assert!(result.is_playable);
    assert!(!result.is_complete, "{result:?}");
    assert_eq!(result.failure_reason, Some(FailureReason::WindowClosed));
}

#[test]
fn fake_ffmpeg_normal_stop_is_complete() {
    let dir = tempfile::tempdir().unwrap();
    let (_tx, audio) = audio();
    let mut rec = ScreenRecorder::start(options(dir.path(), "ok.mp4"), audio).expect("start");
    std::thread::sleep(Duration::from_millis(200));
    assert!(rec.is_running());
    let result = rec.stop();
    assert!(result.is_complete, "{result:?}");
    assert!(result.is_playable);
    assert!(result.failure_reason.is_none());
}
