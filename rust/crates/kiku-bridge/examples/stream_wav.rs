//! A command-line stand-in for the extension's tab-audio path: streams a 16 kHz mono s16 WAV to a
//! running bridge (`kiku-cli serve` or the app) in 100 ms frames on the wall clock, prints every
//! server message as a JSON line on stdout and a latency summary on stderr.
//!
//! ```text
//! KIKU_BRIDGE_TOKEN=XXXX-... cargo run -p kiku-bridge --example stream_wav -- clip.wav --language ja [--port 47631]
//!     [--seconds 60] [--speed 1.0] [--translate --target zh] [--origin chrome-extension://<id>]
//! ```
//!
//! It sends the origin of the bundled extension by default, exactly like the browser would.

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

struct Args {
    wav: String,
    port: u16,
    token: String,
    origin: String,
    language: String,
    target: Option<String>,
    translate: bool,
    seconds: f64,
    speed: f64,
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        wav: String::new(),
        port: kiku_bridge::DEFAULT_PORT,
        token: std::env::var("KIKU_BRIDGE_TOKEN").unwrap_or_default(),
        origin: format!("chrome-extension://{}", kiku_bridge::EXTENSION_ID),
        language: "ja".into(),
        target: None,
        translate: false,
        seconds: 1e9,
        speed: 1.0,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--port" => a.port = value()?.parse().map_err(|e| format!("--port: {e}"))?,
            "--token" => a.token = value()?,
            "--origin" => a.origin = value()?,
            "--language" => a.language = value()?,
            "--target" => a.target = Some(value()?),
            "--translate" => a.translate = true,
            "--seconds" => a.seconds = value()?.parse().map_err(|e| format!("--seconds: {e}"))?,
            "--speed" => a.speed = value()?.parse().map_err(|e| format!("--speed: {e}"))?,
            s if s.starts_with("--") => return Err(format!("unknown flag {s}")),
            s => a.wav = s.to_string(),
        }
    }
    if a.wav.is_empty() {
        return Err("usage: stream_wav <file.wav> [--language ja] [--port N] [--token T] [--seconds S] [--speed X] [--translate --target zh]".into());
    }
    if !(a.speed > 0.0 && a.speed <= 1.5) {
        return Err("--speed must be in (0, 1.5] (the server drops audio faster than 1.5x real time)".into());
    }
    Ok(a)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("stream_wav: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args = parse()?;
    let mut pcm = kiku_speech::read_pcm16_mono(std::path::Path::new(&args.wav))?;
    pcm.truncate(((args.seconds * 16_000.0) as usize).min(pcm.len()));
    let mut req = format!("ws://127.0.0.1:{}/", args.port).into_client_request().map_err(|e| e.to_string())?;
    req.headers_mut().insert("Origin", args.origin.parse().map_err(|_| "bad --origin")?);
    let (ws, _) = tokio_tungstenite::connect_async(req).await.map_err(|e| format!("connect: {e}"))?;
    let (mut tx, mut rx) = ws.split();
    let send = |v: Value| Message::text(v.to_string());
    tx.send(send(json!({"type": "hello", "protocol": kiku_bridge::PROTOCOL_VERSION, "token": args.token, "client": "stream_wav"})))
        .await
        .map_err(|e| e.to_string())?;
    let welcome = next_json(&mut rx).await.ok_or("closed before welcome")?;
    println!("{welcome}");
    if welcome["type"] != "welcome" {
        return Err(format!("not paired: {welcome}"));
    }
    let mut start = json!({"type": "start_audio", "language": args.language, "translate": args.translate});
    if let Some(t) = &args.target {
        start["target_language"] = json!(t);
    }
    let load = Instant::now();
    tx.send(send(start)).await.map_err(|e| e.to_string())?;
    let started = next_json(&mut rx).await.ok_or("closed before audio_started")?;
    println!("{started}");
    if started["type"] != "audio_started" {
        return Err(format!("audio refused: {started}"));
    }
    eprintln!("stream_wav: engine ready in {} ms; streaming {:.1} s at {}x", load.elapsed().as_millis(), pcm.len() as f64 / 16_000.0, args.speed);

    let clock = Instant::now();
    let speed = args.speed;
    let feeder = tokio::spawn(async move {
        for (i, chunk) in pcm.chunks(1_600).enumerate() {
            let due = Duration::from_secs_f64(i as f64 * 0.1 / speed);
            if let Some(wait) = due.checked_sub(clock.elapsed()) {
                tokio::time::sleep(wait).await;
            }
            let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
            if tx.send(Message::binary(bytes)).await.is_err() {
                return None;
            }
        }
        tx.send(Message::text(json!({"type": "stop_audio"}).to_string())).await.ok()?;
        Some(tx)
    });

    let mut finals = 0usize;
    let mut partials = 0usize;
    let mut translations = 0usize;
    let mut latencies = Vec::new();
    while let Some(m) = next_json(&mut rx).await {
        println!("{m}");
        match m["type"].as_str().unwrap_or("") {
            "partial" => partials += 1,
            "final" => {
                finals += 1;
                // Wall time when the end of this caption's audio was sent.
                let sent_end = m["end"].as_f64().unwrap_or(0.0) / speed;
                latencies.push(clock.elapsed().as_secs_f64() - sent_end);
            }
            "translation" => translations += 1,
            "audio_stopped" => break,
            _ => {}
        }
    }
    let _tx = feeder.await.map_err(|e| e.to_string())?;
    latencies.sort_by(f64::total_cmp);
    let pct = |p: f64| latencies.get(((latencies.len() as f64 - 1.0) * p).round() as usize).copied().unwrap_or(f64::NAN);
    eprintln!(
        "stream_wav: {finals} finals, {partials} partials, {translations} translations; final latency p50 {:.2} s, p90 {:.2} s, max {:.2} s",
        pct(0.5),
        pct(0.9),
        latencies.last().copied().unwrap_or(f64::NAN)
    );
    Ok(())
}

async fn next_json<S>(rx: &mut S) -> Option<Value>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    while let Some(msg) = rx.next().await {
        match msg {
            Ok(Message::Text(t)) => return serde_json::from_str(t.as_str()).ok(),
            Ok(Message::Close(frame)) => {
                eprintln!("stream_wav: closed {frame:?}");
                return None;
            }
            Ok(_) => continue,
            Err(e) => {
                eprintln!("stream_wav: {e}");
                return None;
            }
        }
    }
    None
}
