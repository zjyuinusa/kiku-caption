// The connection to KikuCaption (kiku-bridge, protocol 1; see KikuCaption/docs/BrowserExtension.md).
// Used by the background worker (translation) and by the offscreen document (tab audio).

export const PROTOCOL_VERSION = 1;
export const DEFAULT_PORT = 47631;

export type Welcome = {
  type: "welcome";
  protocol: number;
  server: string;
  mode: string;
  languages: string[];
  audio: { available: boolean; reason?: string };
  translation: boolean;
};

export type CueOut = { id: number; text?: string; error?: string };

/** Messages the server pushes (captions of an audio session, errors without a request id...). */
export type ServerEvent =
  | { type: "partial"; text: string; stable: string }
  | { type: "final"; seq: number; text: string; start: number; end: number; language: string; speaker?: string }
  | { type: "translation"; seq: number; text: string }
  | { type: "translation_failed"; seq: number; code: string }
  | { type: "segment_failed"; start: number; end: number; code: string }
  | { type: "audio_started"; language: string; mode: string }
  | { type: "audio_stopped"; reason: string }
  | { type: "error"; code: string; message: string; req_id?: number }
  | { type: "status"; audio_active: boolean; translation: boolean; dropped_audio_seconds: number }
  | { type: "pong"; t?: number };

export type ConnectionState = "idle" | "connecting" | "connected" | "unauthorized" | "unreachable" | "closed";

export class KikuError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

/** The subset of the browser WebSocket the client uses (tests pass a fake). */
export interface SocketLike {
  binaryType: string;
  readyState: number;
  onopen: ((ev: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  onclose: ((ev: { code: number; reason: string }) => void) | null;
  onerror: ((ev: unknown) => void) | null;
  send(data: string | ArrayBuffer): void;
  close(code?: number, reason?: string): void;
}

export type SocketFactory = (url: string) => SocketLike;

export type ClientOptions = {
  port: number;
  token: string;
  client: string;
  onEvent?: (ev: ServerEvent) => void;
  onClose?: (state: ConnectionState, detail: string) => void;
  socket?: SocketFactory;
  /** Milliseconds before a request without an answer fails. */
  requestTimeout?: number;
};

type Pending = { resolve: (v: CueOut[]) => void; reject: (e: KikuError) => void; timer: ReturnType<typeof setTimeout> };

export class KikuClient {
  state: ConnectionState = "idle";
  welcome: Welcome | null = null;
  private ws: SocketLike | null = null;
  private nextReq = 1;
  private pending = new Map<number, Pending>();
  private readonly o: ClientOptions;

  constructor(options: ClientOptions) {
    this.o = options;
  }

  /** Opens the socket, sends `hello` and resolves with `welcome`. */
  connect(): Promise<Welcome> {
    this.close();
    const factory: SocketFactory = this.o.socket ?? ((url) => new WebSocket(url) as unknown as SocketLike);
    const ws = factory(`ws://127.0.0.1:${this.o.port}/`);
    ws.binaryType = "arraybuffer";
    this.ws = ws;
    this.state = "connecting";
    return new Promise<Welcome>((resolve, reject) => {
      let opened = false;
      let settled = false;
      const fail = (state: ConnectionState, code: string, message: string) => {
        this.state = state;
        if (!settled) {
          settled = true;
          reject(new KikuError(code, message));
        }
      };
      ws.onopen = () => {
        opened = true;
        ws.send(JSON.stringify({ type: "hello", protocol: PROTOCOL_VERSION, token: this.o.token, client: this.o.client }));
      };
      ws.onerror = () => {};
      ws.onclose = (ev) => {
        const wasConnected = this.state === "connected";
        if (ev.code === 4401) fail("unauthorized", "unauthorized", "pairing token does not match");
        else if (!opened) fail("unreachable", "unreachable", "KikuCaption is not reachable");
        else fail("closed", "closed", ev.reason || `closed (${ev.code})`);
        this.failAll(new KikuError("closed", "connection closed"));
        if (this.ws === ws) this.ws = null;
        if (wasConnected || settled) this.o.onClose?.(this.state, ev.reason);
      };
      ws.onmessage = (ev) => {
        if (typeof ev.data !== "string") return;
        let msg: Record<string, unknown>;
        try {
          msg = JSON.parse(ev.data);
        } catch {
          return;
        }
        if (msg.type === "welcome") {
          this.state = "connected";
          this.welcome = msg as unknown as Welcome;
          if (!settled) {
            settled = true;
            resolve(this.welcome);
          }
          return;
        }
        if (!settled && msg.type === "error") {
          const code = String(msg.code ?? "error");
          fail(code === "unauthorized" ? "unauthorized" : "closed", code, String(msg.message ?? code));
          return;
        }
        this.dispatch(msg);
      };
    });
  }

  private dispatch(msg: Record<string, unknown>) {
    const reqId = typeof msg.req_id === "number" ? msg.req_id : null;
    if (reqId !== null && this.pending.has(reqId)) {
      const p = this.pending.get(reqId)!;
      this.pending.delete(reqId);
      clearTimeout(p.timer);
      if (msg.type === "translated") p.resolve((msg.cues as CueOut[]) ?? []);
      else p.reject(new KikuError(String(msg.code ?? "error"), String(msg.message ?? "")));
      return;
    }
    this.o.onEvent?.(msg as unknown as ServerEvent);
  }

  private failAll(err: KikuError) {
    for (const p of this.pending.values()) {
      clearTimeout(p.timer);
      p.reject(err);
    }
    this.pending.clear();
  }

  get connected(): boolean {
    return this.state === "connected" && !!this.ws;
  }

  send(msg: object): void {
    if (!this.connected) throw new KikuError("not_connected", "not connected to KikuCaption");
    this.ws!.send(JSON.stringify(msg));
  }

  sendBinary(buf: ArrayBuffer): boolean {
    if (!this.connected) return false;
    this.ws!.send(buf);
    return true;
  }

  /** Translates cue texts; resolves with one entry per cue (text or error code). */
  translate(source: string, target: string, cues: { id: number; text: string }[], context: string[] = []): Promise<CueOut[]> {
    const reqId = this.nextReq++;
    return new Promise<CueOut[]>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(reqId);
        reject(new KikuError("timeout", "translation timed out"));
      }, this.o.requestTimeout ?? 90_000);
      this.pending.set(reqId, { resolve, reject, timer });
      try {
        this.send({ type: "translate", req_id: reqId, source_language: source, target_language: target, cues, context });
      } catch (e) {
        clearTimeout(timer);
        this.pending.delete(reqId);
        reject(e as KikuError);
      }
    });
  }

  close(): void {
    const ws = this.ws;
    this.ws = null;
    if (ws) {
      ws.onclose = null;
      ws.onmessage = null;
      try {
        ws.close(1000, "bye");
      } catch {
        // already closed
      }
    }
    this.failAll(new KikuError("closed", "connection closed"));
    if (this.state !== "unauthorized") this.state = "idle";
  }
}
