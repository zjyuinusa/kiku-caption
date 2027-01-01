import { strings } from "./strings";
import { LANG_SEARCH, UI_TARGET, normalizeUiLang, type UiLang } from "./lang-index";

export type Lang = UiLang;
export { UI_LANGUAGE_IDS, UI_LANGUAGE_NATIVE, normalizeUiLang } from "./lang-index";

type Pack = Record<string, string>;

const packs: Partial<Record<Lang, Pack>> = {
  "zh-CN": strings["zh-CN"] as Pack,
  "en-US": strings["en-US"] as Pack,
  "ja-JP": strings["ja-JP"] as Pack,
};

const loaders: Partial<Record<Lang, () => Promise<{ default: Pack }>>> = {
  "ko-KR": () => import("./locales/ko-KR"),
  "es-ES": () => import("./locales/es-ES"),
  "fr-FR": () => import("./locales/fr-FR"),
  "de-DE": () => import("./locales/de-DE"),
  "pt-BR": () => import("./locales/pt-BR"),
  "it-IT": () => import("./locales/it-IT"),
  "ru-RU": () => import("./locales/ru-RU"),
  "hi-IN": () => import("./locales/hi-IN"),
  "id-ID": () => import("./locales/id-ID"),
  "vi-VN": () => import("./locales/vi-VN"),
  "th-TH": () => import("./locales/th-TH"),
  "tr-TR": () => import("./locales/tr-TR"),
};

class Locale {
  lang = $state<Lang>("zh-CN");
  /** Bumped when a lazy pack arrives so every `t()` caller re-renders. */
  rev = $state(0);
}

export const locale = new Locale();

function lookup(pack: Pack | undefined, key: string): string | undefined {
  if (!pack || !Object.prototype.hasOwnProperty.call(pack, key)) return undefined;
  return pack[key];
}

/** Loads a language pack if needed. Unknown values become zh-CN.
 *  Resolves when the pack is in memory (or the fallbacks are all that will be shown). */
export function setLang(value: string | undefined | null): Promise<void> {
  const next = normalizeUiLang(value);
  document.documentElement.lang = next;
  locale.lang = next;
  if (packs[next] || !loaders[next]) return Promise.resolve();
  return loaders[next]!()
    .then((mod) => {
      packs[next] = mod.default;
      locale.rev += 1;
    })
    .catch(() => {
      /* Keep English, then Chinese, via t(). */
    });
}

/** Looks a key up (current language, then English, then Chinese, then the key itself)
 *  and fills {0}, {1}… Reading `locale.lang` and `locale.rev` re-renders on change. */
export function t(key: string, ...args: Array<string | number>): string {
  const lang = locale.lang;
  void locale.rev;
  const text =
    lookup(packs[lang], key) ??
    lookup(packs["en-US"], key) ??
    lookup(packs["zh-CN"], key) ??
    key;
  return args.length ? text.replace(/\{(\d+)\}/g, (_, i) => String(args[Number(i)] ?? "")) : text;
}

/** The text of `key`, or "" when there is none. */
export function tOr(key: string, fallback = ""): string {
  const text = t(key);
  return text === key ? fallback : text;
}

/** Translation target that follows the interface language. Unknown values follow Chinese. */
export function uiTarget(ui: string | undefined | null): string {
  return UI_TARGET[normalizeUiLang(ui)];
}

/** The one source of language names: `Lang.<code>` in the current pack. Unknown codes show as they are. */
export function langName(code: string | undefined | null): string {
  if (!code) return "—";
  return tOr("Lang." + code) || tOr("Lang." + code.toLowerCase().split(/[-_]/)[0], code);
}

/** A language's names in every interface language, for searching. */
export function langNames(code: string): string[] {
  const names = new Set<string>(LANG_SEARCH[code] ?? []);
  for (const pack of Object.values(packs)) {
    const n = pack?.["Lang." + code];
    const a = pack?.["LangAlias." + code];
    if (n) names.add(n);
    if (a) names.add(a);
  }
  return [...names];
}

export function langList(codes: readonly string[]): string {
  return codes.map((c) => langName(c)).join(t("Lang.Separator"));
}

/** A text of the model list in the interface language. New languages fall back to English. */
export function localized(text: Record<string, string> | undefined): string {
  if (!text) return "";
  const lang = locale.lang;
  void locale.rev;
  return text[lang] || text[lang.split("-")[0]] || text.en || text.zh || Object.values(text).find((v) => !!v) || "";
}
