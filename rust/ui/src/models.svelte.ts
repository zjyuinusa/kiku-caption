// Installed models and the languages they make available, shared by every page. The market
// opens above any page and refreshes this after each action.

import { api, bytes, CAPTION_LANGUAGES, errorText, localLanguage, on, type DependencyCheck, type InstallProgress, type LocalModelChoices, type MarketModel, type MarketView, type Settings, type WindowsTtsStatus } from "./api";
import { langList, langName, locale, localized, t, tOr } from "./i18n.svelte";
import { activeFor, availableLanguages, type MarketFilter } from "./market";
import { app } from "./store.svelte";

/** The value of 「自动（API）」 in a recognition language picker. */
export const API_CHOICE = "@api";

export function modelName(m: MarketModel): string {
  const name = localized(m.name);
  // A name derived from the id alone gives way to the app's own text.
  const derived = !name || name === m.id || name === m.family || name === `${m.family} ${m.sizeLabel}`;
  if (!derived) return name;
  const own = m.nameKey ? tOr(m.nameKey) : "";
  if (own) return own;
  if (name && name === m.family && m.kind === "asr" && m.languages.length > 0 && m.languages.length <= 2) {
    return `${name} ${m.languages.map((c) => langName(c)).join(" / ")}`;
  }
  return name || m.id;
}

class ModelsStore {
  choices = $state<LocalModelChoices | null>(null);
  /** The first answer about the available languages has arrived (or failed). */
  loaded = $state(false);
  view = $state<MarketView | null>(null);
  windowsTts = $state<WindowsTtsStatus | null>(null);
  checks = $state<DependencyCheck[]>([]);
  overall = $state("");
  checkedAt = $state("");
  asrReady = $state(true);
  market = $state<MarketFilter | null>(null);
  checking = $state(false);
  /** The user pressed 「检查更新」 and it failed. */
  checkFailed = $state(false);
  downloading = $state<string | null>(null);
  progress = $state<InstallProgress | null>(null);
  busy = $state(false);
  error = $state("");
  /** Bumped after every install, uninstall or choice. */
  revision = $state(0);
  /** A request to show the API settings. */
  openApiSettings = $state(false);

  get models(): MarketModel[] {
    return this.view?.models ?? [];
  }

  get available() {
    return availableLanguages(this.choices);
  }

  get availableCodes(): string[] {
    return this.available.map((l) => l.code);
  }

  get allCodes(): string[] {
    const base = this.choices?.languages?.length ? this.choices.languages.map((l) => l.code) : [...CAPTION_LANGUAGES];
    const extra = this.windowsTts?.languages ?? this.models.filter((m) => m.kind === "tts").flatMap((m) => m.languages);
    return [...base, ...extra.filter((c) => !base.includes(c))];
  }

  get percent(): number {
    const p = this.progress;
    return p?.totalBytes ? Math.max(0, Math.min(100, Math.round((p.completedBytes / p.totalBytes) * 100))) : 0;
  }

  find(id: string | null | undefined): MarketModel | undefined {
    return id ? this.models.find((m) => m.id === id) : undefined;
  }

  nameOf(id: string): string {
    const m = this.find(id);
    return m ? modelName(m) : id;
  }

  activeModel(code: string): MarketModel | undefined {
    return this.find(this.available.find((l) => l.code === code)?.activeId);
  }

  /** `value` when it can be used now, else "". Never turns a local language into the API. */
  usable(value: string): string {
    return value === API_CHOICE || this.availableCodes.includes(value) ? value : "";
  }

  /** The stored choice of the settings, whether or not its model is installed. */
  storedChoice(s: Settings | null): string {
    if (!s) return "";
    return s.CaptionMode === "LlmApi" ? API_CHOICE : localLanguage(s.LocalRecognitionLanguage);
  }

  /** What a picker shows for the settings: API_CHOICE, a language code, or "" when the stored
   *  local language has no model. Never changes the settings. */
  choiceOf(s: Settings | null): string {
    return this.usable(this.storedChoice(s));
  }

  /** The market filter that helps when `code` has no model. */
  filterFor(code: string): Partial<MarketFilter> {
    return { language: this.allCodes.includes(code) ? code : "", type: "asr" };
  }

  /** Applies a choice the user made in a picker. */
  async choose(value: string) {
    if (value === API_CHOICE) await app.update({ CaptionMode: "LlmApi" });
    else if (this.availableCodes.includes(value)) await app.update({ CaptionMode: "LocalCtc", LocalRecognitionLanguage: value });
    void this.check().catch(() => {});
  }

  async refresh() {
    const [choices, view, tts] = await Promise.allSettled([api.localModelChoices(), api.modelMarket(), api.windowsTtsStatus()]);
    if (choices.status === "fulfilled") this.choices = choices.value;
    if (view.status === "fulfilled") this.view = view.value;
    else this.error = errorText(view.reason);
    if (tts.status === "fulfilled") this.windowsTts = tts.value;
    this.loaded = true;
  }

  async refreshApi() {
    try {
      const c = await api.apiConfig();
      this.asrReady = c.status.find((s) => s.feature === "asr")?.ready ?? false;
      app.keySet = c.status.find((s) => s.feature === "translation")?.ready ?? false;
    } catch {
      // Keep what was known.
    }
  }

  async check() {
    const r = await api.environment();
    this.checks = r.checks;
    this.overall = r.overall;
    this.checkedAt = new Date().toLocaleTimeString(locale.lang);
    return r;
  }

  open(filter: Partial<MarketFilter> = {}) {
    if (!this.downloading) this.error = "";
    this.checkFailed = false;
    this.market = { language: "", type: "all", ...filter };
    void this.refresh();
    void this.check().catch(() => {});
    void this.checkList(false);
  }

  close() {
    this.market = null;
  }

  async checkList(force: boolean) {
    if (this.checking) return;
    this.checking = true;
    this.checkFailed = false;
    try {
      this.view = await api.refreshModelMarket(force);
      this.windowsTts = await api.windowsTtsStatus().catch(() => this.windowsTts);
      this.checkFailed = force && this.view.checkFailed;
    } catch {
      // The list shown stays.
      this.checkFailed = force;
    } finally {
      this.checking = false;
    }
  }

  private async changed() {
    try {
      app.settings = await api.settings();
    } catch {
      // `settings-changed` follows.
    }
    await this.refresh();
    this.revision += 1;
    void this.refreshApi();
    void this.check().catch(() => {});
  }

  async download(m: MarketModel) {
    if (this.downloading || this.busy || m.needsNewerApp) return;
    this.downloading = m.id;
    this.progress = null;
    this.error = "";
    try {
      await api.downloadModel(m.id);
    } catch (e) {
      const text = errorText(e);
      if (!text.toLowerCase().includes("cancel")) {
        this.error = t("Models.Error", text);
        if (!this.market) app.notify(this.error, "bad");
      }
    }
    await this.changed();
    this.downloading = null;
    this.progress = null;
  }

  cancel() {
    api.cancelDownload().catch(() => {});
  }

  private async act(action: () => Promise<unknown>) {
    if (this.busy || this.downloading) return;
    this.busy = true;
    this.error = "";
    try {
      await action();
    } catch (e) {
      this.error = errorText(e);
    }
    await this.changed();
    this.busy = false;
  }

  /** Uses a model for its languages, or makes local translation the engine. Leaves the caption
   *  mode alone: only the language picker changes that. */
  async select(m: MarketModel, languages?: string[]) {
    if (!m.installed) return;
    if (m.kind === "translation") await this.act(() => app.update({ TranslationEngine: "Local" }));
    else if (m.kind === "asr") await this.act(() => api.selectLocalModel(m.id, languages));
    else if (m.kind === "tts" && m.id === "windows-system-voices") await this.act(() => api.selectTtsEngine("Windows"));
    else if (m.kind === "tts" && m.id === "supertonic-3") await this.act(() => api.selectTtsEngine("TtsModel"));
  }

  async actVoice(language: string, voiceId: string) {
    await this.act(() => api.setTtsVoice(language, voiceId));
  }

  async actEngine(language: string, engine: string) {
    await this.act(() => api.selectTtsForLanguage(language, engine));
  }

  async useCloudTts() {
    await this.act(() => api.selectTtsEngine("Api"));
  }

  async actModelVoice(language: string, voiceId: string) {
    await this.act(() => api.setTtsModelVoice(language, voiceId));
  }

  async ackLicense() {
    await this.act(() => api.ackTtsLicense());
  }

  async uninstall(m: MarketModel) {
    const used = activeFor(m, this.choices);
    const lost = this.available.filter((l) => l.activeId === m.id && l.installedIds.length < 2).map((l) => l.code);
    const moved = used.filter((c) => !lost.includes(c));
    let text = t("Market.UninstallConfirm", modelName(m), bytes(m.sizeBytes));
    if (moved.length) text += "\n\n" + t("Market.UninstallMoves", langList(moved));
    if (lost.length) text += "\n\n" + t("Market.UninstallLoses", langList(lost));
    if (!confirm(text)) return;
    await this.act(() => api.uninstallModel(m.id));
  }

  connect(): () => void {
    return on("model-progress", (p) => {
      if (p.which === this.downloading) this.progress = p.progress;
    });
  }
}

export const models = new ModelsStore();
