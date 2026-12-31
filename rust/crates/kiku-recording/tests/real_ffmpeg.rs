//! End-to-end with the repository's tools/ffmpeg. Gated: set KIKU_REAL_FFMPEG=1.

#![cfg(windows)]

use kiku_recording::{mp4, probe, windows::window_exists, FailureReason, resolve, CaptureTargetType, RecordingAudio, RecordingOptions, ScreenRecorder};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

fn enabled() -> bool {
    std::env::var("KIKU_REAL_FFMPEG").is_ok_and(|v| v == "1")
}

#[test]
fn records_screen_with_mixed_audio_and_validates() {
    if !enabled() {
        return;
    }
    let r = resolve(None, Path::new(env!("CARGO_MANIFEST_DIR")));
    let ffmpeg = r.ffmpeg.expect("tools/ffmpeg/ffmpeg.exe");
    let caps = probe::probe_capabilities(&ffmpeg);
    assert_ne!(caps.version, "unknown");

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("录制 test.mp4");
    let mut o = RecordingOptions::new(CaptureTargetType::Screen, out.clone(), ffmpeg);
    o.encoder = caps.preferred_encoder().into();

    // A fake meeting mix: a 440 Hz tone fed in 20 ms chunks.
    let (tx, rx) = tokio::sync::mpsc::channel(256);
    let feeder = std::thread::spawn(move || {
        let mut n = 0u64;
        for _ in 0..150 {
            let chunk: Vec<i16> = (0..320)
                .map(|_| {
                    n += 1;
                    ((n as f64 * 440.0 * std::f64::consts::TAU / 16000.0).sin() * 8000.0) as i16
                })
                .collect();
            if tx.blocking_send(Ok(Arc::from(chunk))).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });

    let rec = ScreenRecorder::start(o, RecordingAudio::Mixed(rx)).expect("start");
    std::thread::sleep(Duration::from_secs(3));
    let m = rec.audio_metrics().unwrap();
    assert!(m.real_samples_written > 0, "{m:?}");
    let result = rec.stop();
    feeder.join().unwrap();

    assert!(result.is_complete, "{result:?}");
    assert!(result.file_size_bytes > 0);
    let p = mp4::inspect(&out).unwrap();
    assert!(p.is_playable() && p.has_audio, "{p:?}");
    let (v, a) = (result.video_duration.unwrap().as_secs_f64(), result.audio_duration.unwrap().as_secs_f64());
    // Audio covers the recording clock (~3 s); the video may run on through the shutdown sequence
    // (a short tail after the audio ends), never shorter.
    assert!(a > 2.7 && a < 3.6, "audio {a}");
    assert!(v + 0.2 >= a, "video {v} vs audio {a}");
}

struct TestWindow(std::process::Child);

impl Drop for TestWindow {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An odd-sized window records, and closing it mid-recording is noticed although FFmpeg goes on.
#[test]
fn closing_the_recorded_window_leaves_a_playable_incomplete_file() {
    if !enabled() {
        return;
    }
    const TITLE: &str = "KikuCaption recording test window";
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object Windows.Forms.Form; \
         $f.FormBorderStyle = 'None'; $f.Width = 401; $f.Height = 301; $f.Text = '{TITLE}'; \
         [Windows.Forms.Application]::Run($f)"
    );
    let window = TestWindow(
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .spawn()
            .expect("open a window"),
    );
    let opened = std::time::Instant::now();
    while !window_exists(TITLE) {
        assert!(opened.elapsed() < Duration::from_secs(20), "the test window did not open");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(500));

    let ffmpeg = resolve(None, Path::new(env!("CARGO_MANIFEST_DIR"))).ffmpeg.expect("tools/ffmpeg/ffmpeg.exe");
    let dir = tempfile::tempdir().unwrap();
    let mut o = RecordingOptions::new(CaptureTargetType::Window, dir.path().join("window.mp4"), ffmpeg.clone());
    o.target_title = Some(TITLE.into());
    o.encoder = probe::probe_capabilities(&ffmpeg).preferred_encoder().into();
    let (_tx, rx) = tokio::sync::mpsc::channel(8);
    let mut rec = ScreenRecorder::start(o, RecordingAudio::Mixed(rx)).expect("start");
    std::thread::sleep(Duration::from_secs(3));
    let capturing = rec.is_capturing();
    drop(window);
    assert!(capturing, "an odd-sized window must record: {:?}", rec.stderr_lines());

    let closed = std::time::Instant::now();
    while rec.is_capturing() {
        assert!(closed.elapsed() < Duration::from_secs(2), "the closed window was not noticed");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(2));
    let result = rec.stop();
    assert!(result.is_playable && !result.is_complete, "{result:?}");
    assert_eq!(result.failure_reason, Some(FailureReason::WindowClosed));
}
