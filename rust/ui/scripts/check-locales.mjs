import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const stringsPath = path.join(root, "src", "strings.ts");
const localesDir = path.join(root, "src", "locales");
const NEW = ["ko-KR", "es-ES", "fr-FR", "de-DE", "pt-BR", "it-IT", "ru-RU", "hi-IN", "id-ID", "vi-VN", "th-TH", "tr-TR"];
const HAN = /[\u4e00-\u9fff]/;

function parseQuotedMap(src) {
  const out = {};
  const re = /^\s+"((?:\\.|[^"\\])+)":\s+"((?:\\.|[^"\\])*)"/gm;
  let m;
  while ((m = re.exec(src))) {
    out[JSON.parse(`"${m[1]}"`)] = JSON.parse(`"${m[2]}"`);
  }
  return out;
}

function placeholders(text) {
  return [...text.matchAll(/\{(\d+)\}/g)].map((x) => x[1]).sort().join(",");
}

const stringsSrc = fs.readFileSync(stringsPath, "utf8");
const en = parseQuotedMap(stringsSrc.split('"en-US":')[1].split('"ja-JP":')[0]);
const enKeys = Object.keys(en);
if (enKeys.length < 900) {
  console.error(`en-US key count looks wrong: ${enKeys.length}`);
  process.exit(1);
}

let failed = 0;
for (const lang of NEW) {
  const file = path.join(localesDir, `${lang}.ts`);
  if (!fs.existsSync(file)) {
    console.error(`${lang}: missing ${file}`);
    failed++;
    continue;
  }
  const pack = parseQuotedMap(fs.readFileSync(file, "utf8"));
  const keys = Object.keys(pack);
  const missing = enKeys.filter((k) => !(k in pack));
  const extra = keys.filter((k) => !(k in en));
  if (missing.length || extra.length) {
    console.error(`${lang}: missing ${missing.slice(0, 8).join(", ")} extra ${extra.slice(0, 8).join(", ")}`);
    failed++;
  }
  for (const key of enKeys) {
    if (!(key in pack)) continue;
    const value = pack[key];
    if (value === "" && en[key] !== "") {
      console.error(`${lang}: empty ${key}`);
      failed++;
    }
    if (placeholders(value) !== placeholders(en[key])) {
      console.error(`${lang}: placeholders ${key}: "${value}" vs "${en[key]}"`);
      failed++;
    }
    if (HAN.test(value)) {
      console.error(`${lang}: Chinese characters in ${key}: ${value}`);
      failed++;
    }
  }
}

if (failed) {
  console.error(`locale check failed (${failed})`);
  process.exit(1);
}
console.log(`locale check ok: ${NEW.length} languages, ${enKeys.length} keys`);
