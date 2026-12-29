// Offscreen document: captures the tab (tabCapture stream id from the popup or a shortcut), keeps
// it audible, resamples to 16 kHz mono s16 and streams 100 ms frames to KikuCaption on its own
// connection. Captions come back and are relayed to the tab through the background worker.

import { KikuClient, KikuError, type ServerEvent } from "./lib/client.ts";
import { Framer, floatToInt16, int16ToBytes, Resampler } from "./lib/resample.ts";
import type { OffscreenEvent } from "./lib/settings.ts";

type StartMessage = {
  target: "offscreen";
  type: "start";
  streamId: string;
  port: number;
  token: string;
  client: string;
  language: string;
  targetLanguage: string;
  translate: boolean;
};

type Session = {
  stream: MediaStream;
  ctx: AudioContext;
  client: KikuClient;
  stopped: boolean;
};

let session: Session | null = null;

function emit(event: OffscreenEvent) {
  chrome.runtime.sendMessage({ type: "offscreen-event", event }).catch(() => {});
}

async function start(m: StartMessage) {
  await stop("restart", false);
  emit({ kind: "state", state: "starting" });
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: { mandatory: { chromeMediaSource: "tab", chromeMediaSourceId: m.streamId } } as unknown as MediaTrackConstraints,
    video: false,
  });
  const ctx = new AudioContext();
  const source = ctx.createMediaStreamSource(stream);
  // Capturing a tab mutes it; route it back to the speakers so the user still hears the video.
  source.connect(ctx.destination);

  let started: ((ev: ServerEvent) => void) | null = null;
  const client = new KikuClient({
    port: m.port,
    token: m.token,
    client: m.client,
    onEvent: (ev) => {
      if (started && (ev.type === "audio_started" || ev.type === "error")) {
        started(ev);
        return;
      }
      if (ev.type === "audio_stopped") {
        void stop(ev.reason, true);
        return;
      }
      emit({ kind: "caption", msg: ev as unknown as Record<string, unknown> });
    },
    onClose: () => void stop("disconnected", true),
  });
  const s: Session = { stream, ctx, client, stopped: false };
  session = s;
  try {
    const welcome = await client.connect();
    if (!welcome.audio.available) throw new KikuError("audio_unavailable", welcome.audio.reason ?? "audio unavailable");
    const reply = await new Promise<ServerEvent>((resolve) => {
      started = resolve;
      client.send({
        type: "start_audio",
        language: m.language,
        target_language: m.targetLanguage,
        translate: m.translate && welcome.translation,
      });
    });
    started = null;
    if (reply.type !== "audio_started") {
      const e = reply as { code?: string; message?: string };
      throw new KikuError(e.code ?? "error", e.message ?? "");
    }
    await ctx.audioWorklet.addModule("worklet.js");
    const node = new AudioWorkletNode(ctx, "kiku-capture", { numberOfInputs: 1, numberOfOutputs: 1 });
    const mute = ctx.createGain();
    mute.gain.value = 0;
    source.connect(node);
    node.connect(mute).connect(ctx.destination);
    const resampler = new Resampler(ctx.sampleRate);
    const framer = new Framer();
    node.port.onmessage = (e: MessageEvent<Float32Array>) => {
      if (s.stopped) return;
      for (const frame of framer.push(floatToInt16(resampler.push(e.data)))) client.sendBinary(int16ToBytes(frame));
    };
    stream.getAudioTracks()[0]?.addEventListener("ended", () => void stop("tab_closed", true));
    emit({ kind: "state", state: "running", language: reply.language });
  } catch (e) {
    await stop("error", false);
    const code = e instanceof KikuError ? e.code : "capture_failed";
    emit({ kind: "state", state: "error", error: code });
    throw e;
  }
}

async function stop(reason: string, report: boolean) {
  const s = session;
  if (!s || s.stopped) return;
  s.stopped = true;
  session = null;
  for (const t of s.stream.getTracks()) t.stop();
  await s.ctx.close().catch(() => {});
  if (s.client.connected) {
    try {
      s.client.send({ type: "stop_audio" });
    } catch {
      // closed meanwhile
    }
    // Give the last final a moment to arrive before closing.
    await new Promise((r) => setTimeout(r, 1500));
  }
  s.client.close();
  if (report) emit({ kind: "state", state: "idle", error: reason });
}

chrome.runtime.onMessage.addListener((raw: unknown, _sender, reply) => {
  const m = raw as { target?: string; type?: string };
  if (m.target !== "offscreen") return false;
  if (m.type === "start") {
    start(raw as StartMessage).then(
      () => reply({ ok: true }),
      (e) => reply({ ok: false, error: e instanceof KikuError ? e.code : String(e) }),
    );
    return true;
  }
  if (m.type === "stop") {
    stop("stopped", true).then(() => reply({ ok: true }));
    return true;
  }
  return false;
});
