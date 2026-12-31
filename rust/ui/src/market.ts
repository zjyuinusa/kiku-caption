// Filtering, ordering and grouping for the model market. Everything comes from the model's data.

import type { LanguageModels, LocalModelChoices, MarketModel } from "./api";

export type MarketType = "all" | "asr" | "translation" | "tts" | "other";

export interface MarketFilter {
  /** Language code, or "" for all. */
  language: string;
  type: MarketType;
}

export function typeOf(m: MarketModel): Exclude<MarketType, "all"> {
  return m.kind === "asr" || m.kind === "translation" || m.kind === "tts" ? m.kind : "other";
}

/** The languages a model can be chosen for: the backend's list when it knows the model. */
export function servedBy(m: MarketModel, choices: LocalModelChoices | null): string[] {
  if (m.kind !== "asr") return m.languages;
  const known = (choices?.languages ?? []).filter((l) => l.modelIds.includes(m.id)).map((l) => l.code);
  return known.length ? known : m.languages;
}

export function activeFor(m: MarketModel, choices: LocalModelChoices | null): string[] {
  return (choices?.languages ?? []).filter((l) => l.activeId === m.id).map((l) => l.code);
}

export function availableLanguages(choices: LocalModelChoices | null): LanguageModels[] {
  return (choices?.languages ?? []).filter((l) => l.installedIds.length > 0 && !!l.activeId);
}

/** Languages that run the same model, in the order of their first language. */
export function groupByModel(languages: LanguageModels[]): Array<{ id: string; codes: string[] }> {
  const groups = new Map<string, string[]>();
  for (const l of languages) {
    if (!l.activeId) continue;
    groups.set(l.activeId, [...(groups.get(l.activeId) ?? []), l.code]);
  }
  return [...groups].map(([id, codes]) => ({ id, codes }));
}

export type Tier = "strong" | "standard" | "light";

export function tierOf(choices: LocalModelChoices | null): Tier {
  if (choices?.recommendStreaming) return "strong";
  const cpu = choices?.cpu;
  return cpu && cpu.physicalCores <= 4 && !cpu.vnni ? "light" : "standard";
}

/** At most one recommended model per language: the first marked for this kind of computer, in
 *  the backend's order of preference, else the first that fits. Without a language, the picks
 *  of all languages together. */
export function recommendedIds(models: MarketModel[], tier: Tier, language: string, choices: LocalModelChoices | null): Set<string> {
  const usable = models.filter((m) => m.kind === "asr" && !m.needsNewerApp);
  const byId = new Map(usable.map((m) => [m.id, m]));
  const codes = language ? [language] : [...new Set(usable.flatMap((m) => servedBy(m, choices)))];
  const fits = (m: MarketModel) =>
    tier === "strong" ? m.streaming || m.speed === "slow" : tier === "light" ? m.speed === "fast" : !m.streaming && m.speed === "medium";
  const ids = new Set<string>();
  for (const code of codes) {
    const order = choices?.languages?.find((l) => l.code === code)?.modelIds ?? [];
    const known = order.map((id) => byId.get(id)).filter((m): m is MarketModel => !!m);
    const here = [...known, ...usable.filter((m) => !known.includes(m) && servedBy(m, choices).includes(code))];
    const pick = here.find((m) => m.recommendFor === tier) ?? here.find(fits) ?? here.find((m) => !m.streaming) ?? here[0];
    if (pick) ids.add(pick.id);
  }
  return ids;
}

/** Every word of the query must match. A word that is a language code matches that language only. */
export function matches(query: string, codes: readonly string[], haystack: string, known: readonly string[]): boolean {
  const text = haystack.toLowerCase();
  return query
    .toLowerCase()
    .split(/[\s,，、]+/)
    .filter(Boolean)
    .every((word) => (known.includes(word) ? codes.includes(word) : text.includes(word)));
}

const TYPE_ORDER: Record<string, number> = { asr: 0, translation: 1, tts: 2, other: 3 };

/** In use, installed, recommended, rest; models that need a newer app last. */
export function rank(m: MarketModel, inUse: boolean, recommended: boolean): number {
  if (m.needsNewerApp) return 4;
  return inUse ? 0 : m.installed ? 1 : recommended ? 2 : 3;
}

/** Orders models by rank. Within one rank, caption models come first and a family stays together,
 *  smallest first. */
export function sortByRank(models: MarketModel[], rankOf: (m: MarketModel) => number): MarketModel[] {
  const first = new Map<string, number>();
  models.forEach((m, i) => {
    const key = m.family || m.id;
    if (!first.has(key)) first.set(key, i);
  });
  const at = (m: MarketModel) => first.get(m.family || m.id) ?? 0;
  return [...models].sort(
    (a, b) => rankOf(a) - rankOf(b) || TYPE_ORDER[typeOf(a)] - TYPE_ORDER[typeOf(b)] || at(a) - at(b) || a.totalBytes - b.totalBytes,
  );
}

export interface MarketGroup {
  key: string;
  family: string;
  models: MarketModel[];
}

/** Families with several models get a group; single models of one type share a grid. */
export function groupByFamily(models: MarketModel[]): MarketGroup[] {
  const families = new Map<string, MarketModel[]>();
  for (const m of models) {
    const key = `${typeOf(m)}/${m.family || m.id}`;
    families.set(key, [...(families.get(key) ?? []), m]);
  }
  const out: MarketGroup[] = [];
  const singles = new Map<string, MarketGroup>();
  for (const [key, list] of families) {
    const type = typeOf(list[0]);
    if (list.length > 1) {
      out.push({ key, family: list[0].family, models: [...list].sort((a, b) => a.totalBytes - b.totalBytes) });
    } else {
      let g = singles.get(type);
      if (!g) {
        g = { key: `${type}/*`, family: "", models: [] };
        singles.set(type, g);
        out.push(g);
      }
      g.models.push(list[0]);
    }
  }
  return out.sort((a, b) => TYPE_ORDER[typeOf(a.models[0])] - TYPE_ORDER[typeOf(b.models[0])]);
}
