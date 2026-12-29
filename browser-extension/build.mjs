// Bundles each entry point into dist/ and copies the static files next to them.
// dist/ is the folder to "Load unpacked" in chrome://extensions or edge://extensions.
import { build } from "esbuild";
import { cpSync, mkdirSync, rmSync } from "node:fs";

const out = "dist";
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

const entries = {
  background: "src/background.ts",
  offscreen: "src/offscreen.ts",
  worklet: "src/worklet.ts",
  popup: "src/popup.ts",
  "yt-main": "src/content/yt-main.ts",
  overlay: "src/content/overlay.ts",
};

await build({
  entryPoints: entries,
  outdir: out,
  bundle: true,
  // Content scripts and the worklet cannot be ES modules, so every entry is a self-contained IIFE.
  format: "iife",
  target: "chrome116",
  charset: "utf8",
  legalComments: "none",
  logLevel: "info",
});

cpSync("static", out, { recursive: true });
console.log(`built ${out}/`);
