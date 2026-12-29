import { test } from "node:test";
import assert from "node:assert/strict";
import { isTimedtextUrl, originalUrl, pickTrack, sameLanguage, trackInfo, translatedUrl, youtubeLang } from "../src/lib/timedtext.ts";

const player = "https://www.youtube.com/api/timedtext?v=abc123&ei=x&caps=asr&opi=1&xoaf=5&hl=en&ip=0.0.0.0&sparams=ip,expire&signature=SIG&key=yt8&kind=asr&lang=ja&pot=POTTOKEN&fmt=json3&xorb=2";

test("recognises timedtext URLs only", () => {
  assert.ok(isTimedtextUrl(player));
  assert.ok(isTimedtextUrl("/api/timedtext?v=a&lang=en"));
  assert.ok(!isTimedtextUrl("https://evil.example/api/timedtext?v=a"));
  assert.ok(!isTimedtextUrl("https://www.youtube.com/watch?v=a"));
  assert.ok(!isTimedtextUrl("::::"));
});

test("trackInfo reads the track parameters", () => {
  assert.deepEqual(trackInfo(player), { videoId: "abc123", lang: "ja", kind: "asr", tlang: "", fmt: "json3" });
});

test("translatedUrl keeps the player's tokens and adds tlang", () => {
  const u = new URL(translatedUrl(player.replace("fmt=json3", "fmt=srv3"), "zh-Hans"));
  assert.equal(u.searchParams.get("tlang"), "zh-Hans");
  assert.equal(u.searchParams.get("fmt"), "json3");
  assert.equal(u.searchParams.get("pot"), "POTTOKEN");
  assert.equal(u.searchParams.get("signature"), "SIG");
  const back = new URL(originalUrl(u.toString()));
  assert.equal(back.searchParams.get("tlang"), null);
  assert.equal(back.searchParams.get("pot"), "POTTOKEN");
});

test("language helpers", () => {
  assert.equal(youtubeLang("zh"), "zh-Hans");
  assert.equal(youtubeLang("zh-TW"), "zh-Hant");
  assert.equal(youtubeLang("ja"), "ja");
  assert.ok(sameLanguage("en-US", "en"));
  assert.ok(sameLanguage("zh-Hans", "zh"));
  assert.ok(!sameLanguage("ja", "en"));
  assert.ok(!sameLanguage("", "en"));
});

test("pickTrack prefers manual tracks in the preferred language", () => {
  const tracks = [
    { languageCode: "en", kind: "asr" },
    { languageCode: "ja", kind: "asr" },
    { languageCode: "fr" },
    { languageCode: "ja" },
  ];
  assert.equal(pickTrack(tracks, "ja"), tracks[3]);
  assert.equal(pickTrack(tracks.slice(0, 3), "ja"), tracks[1]);
  assert.equal(pickTrack(tracks, "de"), tracks[2]);
  assert.equal(pickTrack(tracks.slice(0, 2), "auto"), tracks[0]);
  assert.equal(pickTrack([], "ja"), null);
});
