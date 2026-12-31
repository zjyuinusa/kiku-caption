import { strings } from "./strings";

export type Lang = "zh-CN" | "en-US" | "ja-JP";

class Locale {
  lang = $state<Lang>("zh-CN");
}

export const locale = new Locale();

export function setLang(value: string | undefined | null) {
  locale.lang = value === "en-US" || value === "ja-JP" ? value : "zh-CN";
  document.documentElement.lang = locale.lang;
}

/** Looks a key up (current language, then Chinese, then the key itself) and fills {0}, {1}…
 *  Reading `locale.lang` here makes every caller re-render when the UI language changes. */
export function t(key: string, ...args: Array<string | number>): string {
  const lang = locale.lang;
  const text =
    (strings[lang] as Record<string, string>)[key] ??
    (strings["zh-CN"] as Record<string, string>)[key] ??
    key;
  return args.length ? text.replace(/\{(\d+)\}/g, (_, i) => String(args[Number(i)] ?? "")) : text;
}

/** The text of `key`, or "" when there is none. */
export function tOr(key: string, fallback = ""): string {
  const text = t(key);
  return text === key ? fallback : text;
}

/** The one source of language names: `Lang.<code>` in strings.ts. Unknown codes show as they are. */
export function langName(code: string | undefined | null): string {
  if (!code) return "—";
  return tOr("Lang." + code) || tOr("Lang." + code.toLowerCase().split(/[-_]/)[0], code);
}

/** A language's names in every interface language, for searching. */
export function langNames(code: string): string[] {
  return Object.values(strings as Record<string, Record<string, string>>)
    .flatMap((s) => [s["Lang." + code], s["LangAlias." + code]])
    .filter((n): n is string => !!n);
}

export function langList(codes: readonly string[]): string {
  return codes.map((c) => langName(c)).join(t("Lang.Separator"));
}

/** A text of the model list in the interface language. */
export function localized(text: Record<string, string> | undefined): string {
  if (!text) return "";
  return text[locale.lang] || text[locale.lang.split("-")[0]] || text.en || Object.values(text).find((v) => !!v) || "";
}
