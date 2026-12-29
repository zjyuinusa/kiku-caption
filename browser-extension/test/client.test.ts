import { test } from "node:test";
import assert from "node:assert/strict";
import { KikuClient, KikuError, type ServerEvent, type SocketLike } from "../src/lib/client.ts";

class FakeSocket implements SocketLike {
  binaryType = "blob";
  readyState = 0;
  onopen: ((ev: unknown) => void) | null = null;
  onmessage: ((ev: { data: unknown }) => void) | null = null;
  onclose: ((ev: { code: number; reason: string }) => void) | null = null;
  onerror: ((ev: unknown) => void) | null = null;
  sent: (string | ArrayBuffer)[] = [];
  url: string;
  constructor(url: string) {
    this.url = url;
  }
  send(data: string | ArrayBuffer) {
    this.sent.push(data);
  }
  close() {
    this.readyState = 3;
  }
  open() {
    this.readyState = 1;
    this.onopen?.({});
  }
  receive(msg: object) {
    this.onmessage?.({ data: JSON.stringify(msg) });
  }
  closed(code: number, reason = "") {
    this.onclose?.({ code, reason });
  }
  json(i: number) {
    return JSON.parse(this.sent[i] as string);
  }
}

const welcome = { type: "welcome", protocol: 1, server: "KikuCaption", mode: "local", languages: ["ja"], audio: { available: true }, translation: true };

function setup(events: ServerEvent[] = []) {
  let sock!: FakeSocket;
  const client = new KikuClient({
    port: 47631,
    token: "TOKEN",
    client: "test",
    socket: (url) => (sock = new FakeSocket(url)),
    onEvent: (e) => events.push(e),
    requestTimeout: 50,
  });
  return { client, sock: () => sock };
}

test("connects to loopback, sends hello first, resolves on welcome", async () => {
  const { client, sock } = setup();
  const p = client.connect();
  assert.equal(sock().url, "ws://127.0.0.1:47631/");
  assert.equal(sock().binaryType, "arraybuffer");
  sock().open();
  assert.deepEqual(sock().json(0), { type: "hello", protocol: 1, token: "TOKEN", client: "test" });
  sock().receive(welcome);
  assert.deepEqual(await p, welcome);
  assert.ok(client.connected);
});

test("4401 means unauthorized; no open means unreachable", async () => {
  const a = setup();
  const pa = a.client.connect();
  a.sock().open();
  a.sock().closed(4401, "unauthorized");
  await assert.rejects(pa, (e: KikuError) => e.code === "unauthorized");
  assert.equal(a.client.state, "unauthorized");

  const b = setup();
  const pb = b.client.connect();
  b.sock().closed(1006);
  await assert.rejects(pb, (e: KikuError) => e.code === "unreachable");
});

test("translate matches answers by req_id and routes events", async () => {
  const events: ServerEvent[] = [];
  const { client, sock } = setup(events);
  const p = client.connect();
  sock().open();
  sock().receive(welcome);
  await p;
  const t1 = client.translate("ja", "zh", [{ id: 1, text: "こんにちは" }], ["前"]);
  const t2 = client.translate("ja", "zh", [{ id: 2, text: "さようなら" }]);
  const r1 = sock().json(1);
  const r2 = sock().json(2);
  assert.equal(r1.type, "translate");
  assert.deepEqual(r1.context, ["前"]);
  assert.notEqual(r1.req_id, r2.req_id);
  sock().receive({ type: "partial", text: "abc", stable: "" });
  sock().receive({ type: "translated", req_id: r2.req_id, cues: [{ id: 2, text: "再见" }] });
  sock().receive({ type: "error", req_id: r1.req_id, code: "rate_limited", message: "slow down" });
  assert.deepEqual(await t2, [{ id: 2, text: "再见" }]);
  await assert.rejects(t1, (e: KikuError) => e.code === "rate_limited");
  assert.deepEqual(events, [{ type: "partial", text: "abc", stable: "" }]);
});

test("requests time out and fail when the socket closes", async () => {
  const { client, sock } = setup();
  const p = client.connect();
  sock().open();
  sock().receive(welcome);
  await p;
  await assert.rejects(client.translate("en", "zh", [{ id: 1, text: "x" }]), (e: KikuError) => e.code === "timeout");
  const pending = client.translate("en", "zh", [{ id: 1, text: "x" }]);
  sock().closed(1001, "bye");
  await assert.rejects(pending, (e: KikuError) => e.code === "closed");
  assert.ok(!client.connected);
  assert.equal(client.sendBinary(new ArrayBuffer(2)), false);
  assert.throws(() => client.send({ type: "ping" }));
});
