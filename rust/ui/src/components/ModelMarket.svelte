<script lang="ts">
  import { untrack } from "svelte";
  import { api, bytes, errorText, type MarketModel } from "../api";
  import { langList, langName, langNames, locale, localized, t, tOr } from "../i18n.svelte";
  import { activeFor, groupByFamily, matches, rank, recommendedIds, servedBy, sortByRank, tierOf, typeOf, type MarketFilter, type MarketGroup, type MarketType } from "../market";
  import { modelName, models } from "../models.svelte";
  import { app } from "../store.svelte";
  import Modal from "./Modal.svelte";

  let { filter }: { filter: MarketFilter } = $props();

  const TYPES: MarketType[] = ["all", "asr", "translation", "tts", "other"];
  const TTS_LANGS = ["zh", "ja", "en"];
  const WINDOWS_TTS = "windows-system-voices";
  const SUPERTONIC = "supertonic-3";
  const SUPER_LANGS = ["ja", "en"];

  let query = $state("");
  let language = $state(untrack(() => filter.language));
  let type = $state<MarketType>(untrack(() => filter.type));
  /** The language checklist of a multilingual model. */
  let picking = $state<{ model: MarketModel; all: string[]; chosen: string[] } | null>(null);
  let licenseOpen = $state(false);
  let licenseText = $state("");
  let licenseModel = $state<MarketModel | null>(null);

  const localTranslation = $derived(app.settings?.TranslationEngine === "Local");
  /** The local translation model in use; settings without the key keep using M2M100. */
  const translationModelId = $derived(app.settings?.TranslationLocalModel || "m2m100-418m");
  const windowsTts = $derived(
    app.settings?.TtsEngine === "Windows" || Object.values(models.windowsTts?.engines ?? {}).includes("Windows"),
  );
  const ttsModel = $derived(
    app.settings?.TtsEngine === "TtsModel" || Object.values(models.windowsTts?.engines ?? {}).includes("TtsModel"),
  );
  const locked = $derived(models.downloading !== null || models.busy);
  let listening = $state("");

  function isWindows(m: MarketModel): boolean {
    return m.id === WINDOWS_TTS;
  }

  function isSupertonic(m: MarketModel): boolean {
    return m.id === SUPERTONIC;
  }

  function engineFor(code: string): string {
    const engine = models.windowsTts?.engines?.[code] ?? app.settings?.TtsEngine ?? "Api";
    return code === "zh" && engine === "TtsModel" ? "Api" : engine;
  }

  function voiceName(v: { gender: string; index: number }): string {
    return t(v.gender === "male" ? "Market.Supertonic.Voice.Male" : "Market.Supertonic.Voice.Female", String(v.index));
  }

  // ---- environment facts the market reacts to ---------------------------------------------------

  const runtimeCheck = $derived(models.checks.find((c) => c.kind === "SherpaRuntime"));
  const runtimeMissing = $derived(!!runtimeCheck && !runtimeCheck.skipped && runtimeCheck.status !== "Ok");
  const diskCheck = $derived(models.checks.find((c) => c.kind === "DiskSpace"));
  /** Free space in bytes from the disk check (`"12.3 GB"`), or null when unknown. */
  const freeBytes = $derived.by(() => {
    const n = parseFloat(diskCheck?.detail ?? "");
    return Number.isFinite(n) ? n * 1024 ** 3 : null;
  });
  const cpu = $derived(models.choices?.cpu ?? null);
  const tier = $derived(tierOf(models.choices));
  const reason = $derived(t(`Market.Why.${tier}`, String(cpu?.physicalCores ?? "?")));

  function served(m: MarketModel): string[] {
    return servedBy(m, models.choices);
  }

  const recommended = $derived(recommendedIds(models.models, tier, language, models.choices));

  function usedFor(m: MarketModel): string[] {
    return m.kind === "asr" ? activeFor(m, models.choices) : [];
  }

  function activeTranslation(m: MarketModel): boolean {
    return localTranslation && m.id === translationModelId;
  }

  function inUse(m: MarketModel): boolean {
    if (!m.installed) return false;
    if (m.kind === "translation") return activeTranslation(m);
    if (isWindows(m)) return windowsTts;
    if (isSupertonic(m)) return ttsModel;
    const used = usedFor(m);
    return language ? used.includes(language) : used.length > 0;
  }

  function canSelect(m: MarketModel): boolean {
    if (!m.installed) return false;
    if (m.kind === "translation") return !activeTranslation(m);
    if (isWindows(m)) return m.installed && !windowsTts;
    if (isSupertonic(m)) return m.installed && !ttsModel;
    if (m.kind !== "asr") return false;
    const used = usedFor(m);
    return language ? !used.includes(language) : served(m).some((c) => !used.includes(c));
  }

  function lowDisk(m: MarketModel): boolean {
    return (!m.installed || m.updateAvailable) && freeBytes !== null && m.totalBytes > freeBytes - 1024 ** 3;
  }

  /** Why "uninstall" is not offered, or "" when it is. */
  function uninstallBlock(m: MarketModel): string {
    if (m.kind === "vad") return t("Market.Block.Required");
    if (m.kind === "translation" && activeTranslation(m)) return t("Market.Block.TranslationInUse");
    if (isSupertonic(m) && ttsModel) return t("Market.Block.TtsInUse");
    if (app.running) return t("Market.Block.Meeting");
    if (m.inUse) return t("Market.Block.Session");
    return "";
  }

  function modeLabel(m: MarketModel): string {
    return m.kind === "asr" ? t(m.streaming ? "Market.Chip.Streaming" : "Market.Chip.Sentence") : "";
  }

  function speedLabel(m: MarketModel): string {
    return m.speed ? tOr(`Market.Speed.${m.speed}`, m.speed) : "";
  }

  function scopeLabel(m: MarketModel, count: number): string {
    return m.kind === "asr" && count ? t(count > 1 ? "Market.Chip.Multi" : "Market.Chip.Single") : "";
  }

  function help(m: MarketModel): string {
    const own = (m.helpKey && tOr(m.helpKey)) || localized(m.help);
    if (own) return own;
    if (m.kind === "asr") return t(m.streaming ? "Market.Help.Streaming" : "Market.Help.Asr");
    if (isWindows(m)) return t("Market.Help.WindowsTts");
    if (isSupertonic(m)) return t("Models.Supertonic3.Help");
    return t(m.kind === "translation" ? "Market.Help.Translation" : m.kind === "vad" ? "Market.Help.Vad" : m.kind === "speaker" ? "Market.Help.Speaker" : "Market.Help.Other");
  }

  /** Technical details stay in the tooltip. */
  function techTip(m: MarketModel): string {
    const tip = m.nameKey ? tOr(`${m.nameKey}.Tip`) : "";
    const facts = [m.id, m.engine, m.revision && t("Market.Revision", m.revision)].filter(Boolean).join(" · ");
    const hotwords = m.kind === "asr" && !m.needsNewerApp && !m.supportsHotwords ? t("Caption.NoHotwordDecoding") : "";
    return [tip, hotwords, facts].filter(Boolean).join("\n");
  }

  function newerTip(m: MarketModel): string {
    return m.minAppVersion ? t("Market.NeedsVersion", m.minAppVersion) : t("Market.NeedsNewerTip");
  }

  function haystack(m: MarketModel): string {
    const codes = served(m);
    return [
      m.id,
      modelName(m),
      ...Object.values(m.name ?? {}),
      m.nameKey ? tOr(m.nameKey) : "",
      m.family,
      m.sizeLabel,
      m.engine,
      ...(m.tags ?? []),
      ...codes.flatMap(langNames),
      modeLabel(m),
      scopeLabel(m, codes.length),
      t(`Market.Type.${typeOf(m)}`),
    ].join("\n");
  }

  const visible = $derived(
    models.models.filter(
      (m) =>
        (type === "all" || typeOf(m) === type) &&
        (!language || served(m).includes(language)) &&
        (!query.trim() || matches(query, served(m), haystack(m), models.allCodes)),
    ),
  );

  const groups = $derived.by((): MarketGroup[] => {
    if (!language) return groupByFamily(visible);
    return visible.length ? [{ key: "ranked", family: "", models: sortByRank(visible, (m) => rank(m, inUse(m), recommended.has(m.id))) }] : [];
  });

  const listStatus = $derived.by(() => {
    const v = models.view;
    if (!v) return "";
    if (v.source === "online" && v.updatedAt) {
      const when = new Date(v.updatedAt * 1000).toLocaleString(locale.lang, { dateStyle: "medium", timeStyle: "short" });
      return t("Market.List.Updated", when);
    }
    return t("Market.List.Builtin");
  });

  function select(m: MarketModel) {
    if (m.kind !== "asr") return void models.select(m);
    if (language) return void models.select(m, [language]);
    const all = served(m);
    if (all.length > 1) picking = { model: m, all, chosen: [...all] };
    else void models.select(m);
  }

  function toggle(code: string, on: boolean) {
    if (!picking) return;
    const chosen = picking.chosen;
    picking.chosen = picking.all.filter((c) => (c === code ? on : chosen.includes(c)));
  }

  function confirmPick() {
    if (!picking || !picking.chosen.length) return;
    const { model, all, chosen } = picking;
    picking = null;
    void models.select(model, chosen.length === all.length ? undefined : [...chosen]);
  }

  function close() {
    if (picking) picking = null;
    else models.close();
  }

  async function listen(code: string) {
    listening = code;
    try {
      const id = models.windowsTts?.chosen?.[code] ?? models.windowsTts?.voices.find((v) => v.language === code)?.id;
      await api.windowsTtsListen(code, id);
    } catch (e) {
      models.error = errorText(e);
    } finally {
      listening = "";
    }
  }

  async function listenSupertonic(code: string) {
    listening = `s-${code}`;
    try {
      const id = models.windowsTts?.modelVoices?.[code] ?? models.windowsTts?.supertonicVoices?.[0]?.id;
      await api.supertonicListen(code, id);
    } catch (e) {
      models.error = errorText(e);
    } finally {
      listening = "";
    }
  }

  async function startDownload(m: MarketModel) {
    if (isSupertonic(m) && !models.windowsTts?.licenseAck) {
      licenseModel = m;
      try {
        licenseText = await api.ttsLicenseText();
        licenseOpen = true;
      } catch (e) {
        models.error = errorText(e);
      }
      return;
    }
    void models.download(m);
  }

  async function confirmLicense() {
    const m = licenseModel;
    licenseOpen = false;
    licenseModel = null;
    if (!m) return;
    await models.ackLicense();
    if (!models.error) void models.download(m);
  }

  async function openSpeech() {
    try {
      await api.openWindowsSpeechSettings();
    } catch (e) {
      models.error = errorText(e);
    }
  }

  function clearFilters() {
    query = "";
    language = "";
    type = "all";
  }
</script>

<Modal title={t("Market.Title")} width={1040} onclose={close}>
  {#snippet actions()}
    <div class="status small muted" role="status">
      <span>{models.checking ? t("Market.List.Checking") : listStatus}</span>
      {#if models.checkFailed && !models.checking}<span>· {t("Market.List.Failed")}</span>{/if}
      <button class="small-btn" disabled={models.checking} onclick={() => models.checkList(true)}>{t("Market.List.Check")}</button>
    </div>
    <span class="spacer"></span>
    <button onclick={() => models.close()}>{t("Market.Close")}</button>
  {/snippet}

  <div class="top">
    <div class="filters">
      <input class="search" type="search" bind:value={query} placeholder={t("Market.Search")} aria-label={t("Market.Search")} />
      <select bind:value={language} aria-label={t("Market.Filter.Language")} title={t("Market.Filter.Language")}>
        <option value="">{t("Market.Filter.AllLanguages")}</option>
        {#each models.allCodes as code (code)}
          <option value={code}>{langName(code)}</option>
        {/each}
      </select>
      <div class="seg" role="group" aria-label={t("Market.Filter.Type")}>
        {#each TYPES as x (x)}
          <button class:on={type === x} aria-pressed={type === x} onclick={() => (type = x)}>{t(`Market.Type.${x}`)}</button>
        {/each}
      </div>
    </div>
    {#if models.error}<p class="notice bad small" role="alert">{models.error}</p>{/if}
  </div>

  <div class="facts small muted">
    {#if cpu}<span>{t("Market.Fact.Cpu", String(cpu.physicalCores), String(cpu.logicalCores))}{cpu.vnni ? " · VNNI" : ""}</span>{/if}
    {#if diskCheck}<span class:warn={diskCheck.status !== "Ok"}>{t("Market.Fact.Disk", diskCheck.detail ?? "?")}</span>{/if}
    {#if runtimeCheck}<span class:warn={runtimeMissing}>{runtimeMissing ? t("Market.Fact.RuntimeMissing") : t("Market.Fact.RuntimeOk")}</span>{/if}
  </div>
  {#if runtimeMissing}<p class="notice bad small">{t("Market.RuntimeMissing")}</p>{/if}
  {#if type === "tts"}
    <div class="voices engines">
      {#each TTS_LANGS as code (code)}
        <label class="voice-row">
          <span>{langName(code)}</span>
          <select
            value={engineFor(code)}
            disabled={locked}
            onchange={(e) => models.actEngine(code, (e.currentTarget as HTMLSelectElement).value)}
          >
            <option value="Api">{t("Voice.TtsEngine.Api")}</option>
            <option value="Windows">{t("Voice.TtsEngine.Windows")}</option>
            {#if code !== "zh"}
              <option value="TtsModel" disabled={!models.windowsTts?.supertonicInstalled}>{t("Voice.TtsEngine.TtsModel")}</option>
            {/if}
          </select>
        </label>
      {/each}
    </div>
  {/if}

  <p class="small muted">
    {#if type === "translation"}
      {localTranslation ? t("Market.Hint.TranslationLocal") : t("Market.Hint.TranslationApi")}
    {:else if type === "other"}
      {t("Market.Hint.Shared")}
    {:else if type === "tts"}
      {t("Market.Hint.Tts")} {t("Market.TtsEngine.PerLanguage")}
    {:else}
      {language ? t("Market.Hint.Language", langName(language)) : t("Market.Hint.All")} {reason}
    {/if}
  </p>

  <div class="groups">
    {#each groups as g (g.key)}
      <section class="group">
        {#if !language}
          <h3>{g.family || t(`Market.Type.${typeOf(g.models[0])}`)}</h3>
        {/if}
        <div class="grid">
          {#each g.models as m (m.id)}
            {@const codes = served(m)}
            {@const current = inUse(m)}
            {@const used = usedFor(m)}
            {@const block = uninstallBlock(m)}
            {@const text = help(m)}
            {@const size = bytes(m.installed && m.sizeBytes ? m.sizeBytes : m.totalBytes)}
            <article class="item" class:current class:later={m.needsNewerApp} aria-label={modelName(m)}>
              <strong title={techTip(m)}>{modelName(m)}</strong>
              <p class="help small muted" title={text}>{text}</p>
              <div class="chips">
                {#if current}
                  <span class="chip accent" title={used.length ? t("Market.UsedFor", langList(used)) : ""}>{t("Market.Current")}</span>
                {/if}
                {#if isWindows(m)}<span class="chip ok">{t("Market.Chip.System")}</span>
                {:else if isSupertonic(m)}<span class="chip">{t("Market.Chip.Synthetic")}</span>
                {:else if m.installed}<span class="chip ok">{t("Market.Chip.Installed")}</span>{/if}
                {#if isSupertonic(m) && m.installed}<span class="chip ok">{t("Market.Chip.Installed")}</span>{/if}
                {#if recommended.has(m.id)}<span class="chip ok" title={reason}>{t("Models.Picker.RecommendedTag")}</span>{/if}
                {#if m.updateAvailable}<span class="chip warn">{t("Models.UpdateAvailable")}</span>{/if}
                {#if m.needsNewerApp}<span class="chip warn" title={newerTip(m)}>{t("Market.Chip.NeedsNewer")}</span>{/if}
                {#if m.newerNeedsApp}<span class="chip warn" title={t("Market.UpdateNeedsNewer")}>{t("Market.Chip.NeedsNewer")}</span>{/if}
              </div>
              <div class="chips">
                {#if codes.length > 3}
                  <button type="button" class="chip more" aria-label={langList(codes)}>
                    {t("Market.Chip.Languages", codes.length)}
                    <span class="pop" aria-hidden="true">{langList(codes)}</span>
                  </button>
                {:else}
                  {#each codes as code (code)}<span class="chip lang">{langName(code)}</span>{/each}
                {/if}
                {#if scopeLabel(m, codes.length)}<span class="chip">{scopeLabel(m, codes.length)}</span>{/if}
                {#if modeLabel(m)}<span class="chip" title={t(m.streaming ? "Market.Chip.Streaming.Tip" : "Market.Chip.Sentence.Tip")}>{modeLabel(m)}</span>{/if}
                {#if isSupertonic(m)}<span class="chip">{size}</span>{:else if m.kind !== "tts" && (m.totalBytes || m.sizeLabel)}<span class="chip">{m.sizeLabel && m.totalBytes ? `${m.sizeLabel} · ${size}` : m.sizeLabel || size}</span>{/if}
                {#if speedLabel(m)}<span class="chip">{speedLabel(m)}</span>{/if}
              </div>

              <div class="foot">
                {#if models.downloading === m.id}
                  <div class="bar"><div style="width: {models.percent}%"></div></div>
                  <div class="actions small">
                    <span>{models.progress ? t(models.progress.phaseKey) : t("Install.Preparing")} {models.percent}%</span>
                    {#if models.progress?.totalBytes}<span class="muted">{bytes(models.progress.completedBytes)} / {bytes(models.progress.totalBytes)}</span>{/if}
                    <span class="spacer"></span>
                    <button onclick={() => models.cancel()}>{t("Models.Cancel")}</button>
                  </div>
                {:else}
                  {#if !m.needsNewerApp && lowDisk(m)}<p class="small remedy">{t("Market.LowDisk")}</p>{/if}
                  {#if isWindows(m)}
                    {#if !m.installed}
                      <p class="small muted">{t("Market.WindowsTts.None")}</p>
                    {:else}
                      <div class="voices">
                        {#each TTS_LANGS as code (code)}
                          {@const here = (models.windowsTts?.voices ?? []).filter((v) => v.language === code)}
                          {#if here.length}
                            <label class="voice-row">
                              <span>{langName(code)}</span>
                              <select
                                value={models.windowsTts?.chosen?.[code] ?? here[0].id}
                                onchange={(e) => models.actVoice(code, (e.currentTarget as HTMLSelectElement).value)}
                              >
                                {#each here as v (v.id)}<option value={v.id}>{v.name}</option>{/each}
                              </select>
                              <button disabled={!!listening} onclick={() => listen(code)}>{listening === code ? t("Market.WindowsTts.Listening") : t("Voice.Test")}</button>
                            </label>
                          {:else}
                            <div class="voice-row">
                              <span class="small warn">{t("Market.WindowsTts.Missing", langName(code))}</span>
                              <button class="small-btn" onclick={() => openSpeech()}>{t("Market.WindowsTts.OpenSettings")}</button>
                            </div>
                          {/if}
                        {/each}
                      </div>
                      <p class="small muted">{t("Market.WindowsTts.PipelineOnly")}</p>
                    {/if}
                  {:else if isSupertonic(m)}
                    {#if m.installed}
                      <div class="voices">
                        {#each SUPER_LANGS as code (code)}
                          <label class="voice-row">
                            <span>{langName(code)}</span>
                            <select
                              value={models.windowsTts?.modelVoices?.[code] ?? models.windowsTts?.supertonicVoices?.[0]?.id ?? "0"}
                              onchange={(e) => models.actModelVoice(code, (e.currentTarget as HTMLSelectElement).value)}
                            >
                              {#each models.windowsTts?.supertonicVoices ?? [] as v (v.id)}<option value={v.id}>{voiceName(v)}</option>{/each}
                            </select>
                            <button disabled={!!listening} onclick={() => listenSupertonic(code)}>{listening === `s-${code}` ? t("Market.WindowsTts.Listening") : t("Voice.Test")}</button>
                          </label>
                        {/each}
                      </div>
                    {/if}
                    <p class="small muted">{t("Market.WindowsTts.PipelineOnly")}</p>
                  {/if}
                  <div class="actions">
                    {#if m.needsNewerApp}
                      <span class="small muted">{newerTip(m)}</span>
                    {:else if isWindows(m)}
                      {#if windowsTts || ttsModel}
                        <button disabled={locked} onclick={() => models.useCloudTts()}>{t("Market.WindowsTts.UseCloud")}</button>
                      {/if}
                      <span class="spacer"></span>
                      {#if canSelect(m)}
                        <button class="primary" disabled={locked} onclick={() => select(m)}>{t("Market.Action.Select")}</button>
                      {/if}
                    {:else if !m.installed}
                      <span class="spacer"></span>
                      <button class="primary" disabled={locked || lowDisk(m)} onclick={() => startDownload(m)}>{t("Market.Action.Download")}</button>
                    {:else}
                      <span title={block}>
                        <button class="danger" class:blocked={!!block} disabled={!!block || locked} title={block} onclick={() => models.uninstall(m)}>{t("Market.Action.Uninstall")}</button>
                      </span>
                      <span class="spacer"></span>
                      {#if m.updateAvailable}
                        <button disabled={locked || lowDisk(m)} title={t("Models.Update.Tip")} onclick={() => startDownload(m)}>{t("Market.Action.Update")}</button>
                      {/if}
                      {#if isSupertonic(m) && (windowsTts || ttsModel)}
                        <button disabled={locked} onclick={() => models.useCloudTts()}>{t("Market.WindowsTts.UseCloud")}</button>
                      {/if}
                      {#if canSelect(m)}
                        <button class="primary" disabled={locked} title={m.kind === "translation" ? t("Market.SelectTranslation") : ""} onclick={() => select(m)}>{t("Market.Action.Select")}</button>
                      {/if}
                    {/if}
                  </div>
                {/if}
              </div>
            </article>
          {/each}
        </div>
      </section>
    {:else}
      {#if !models.view}
        <p class="small muted">{models.error ? "" : t("Common.Loading")}</p>
      {:else}
        <div class="empty">
          <p class="muted">{language && !query.trim() ? t("Market.Empty.Language", langName(language)) : t("Market.Empty")}</p>
          <button onclick={clearFilters}>{t("Market.Empty.Clear")}</button>
        </div>
      {/if}
    {/each}
  </div>
</Modal>

{#if licenseOpen}
  <Modal title={t("Market.Supertonic.LicenseTitle")} width={720} onclose={() => (licenseOpen = false)}>
    <p class="small muted">{t("Market.Supertonic.LicenseHint")}</p>
    <pre class="license">{licenseText}</pre>
    {#snippet actions()}
      <button onclick={() => (licenseOpen = false)}>{t("Common.Cancel")}</button>
      <button class="primary" onclick={confirmLicense}>{t("Market.Supertonic.LicenseAck")}</button>
    {/snippet}
  </Modal>
{/if}

{#if picking}
  <Modal title={t("Market.Pick.Title", modelName(picking.model))} width={480} onclose={() => (picking = null)}>
    <p class="small muted">{t("Market.Pick.Hint")}</p>
    <div class="row">
      <button class="small-btn" onclick={() => picking && (picking.chosen = [...picking.all])}>{t("Market.Pick.All")}</button>
      <button class="small-btn" onclick={() => picking && (picking.chosen = [])}>{t("Market.Pick.None")}</button>
    </div>
    <div class="checklist">
      {#each picking.all as code (code)}
        {@const now = models.available.find((l) => l.code === code)?.activeId}
        <label class="check" title={now ? t("Picker.Uses", models.nameOf(now)) : ""}>
          <input type="checkbox" checked={picking.chosen.includes(code)} onchange={(e) => toggle(code, e.currentTarget.checked)} />
          {langName(code)}
        </label>
      {/each}
    </div>
    {#snippet actions()}
      <button onclick={() => (picking = null)}>{t("Common.Cancel")}</button>
      <button class="primary" disabled={!picking?.chosen.length} onclick={confirmPick}>{t("Market.Action.Select")}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .status {
    order: -1;
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .small-btn {
    font-size: 12px;
    padding: 3px 10px;
  }
  .top {
    position: sticky;
    top: -8px;
    z-index: 2;
    display: grid;
    gap: 8px;
    margin: -8px 0 0;
    padding: 8px 0;
    background: var(--surface);
  }
  .filters {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    align-items: center;
  }
  .search {
    flex: 1 1 220px;
    min-width: 0;
  }
  .seg {
    display: inline-flex;
    flex-wrap: wrap;
    border: 1px solid var(--line);
    border-radius: 8px;
    overflow: hidden;
  }
  .seg button {
    border: 0;
    border-radius: 0;
    background: transparent;
  }
  .seg button.on {
    background: var(--accent-soft);
    font-weight: 600;
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 14px;
  }
  .facts .warn,
  .remedy {
    color: var(--warn);
  }
  .groups {
    display: grid;
    gap: 18px;
    align-content: start;
    min-height: min(420px, 50vh);
  }
  .group {
    display: grid;
    gap: 8px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(280px, 100%), 1fr));
    gap: 10px;
  }
  .item {
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    background: var(--surface);
  }
  .item strong {
    overflow-wrap: anywhere;
  }
  .item.current {
    border-color: var(--accent);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .item.later {
    background: var(--surface-2);
  }
  .help {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .chips:empty {
    display: none;
  }
  .chip.accent {
    color: var(--accent-ink);
    background: var(--accent);
    border-color: var(--accent);
  }
  .chip.lang,
  .chip.more {
    color: var(--ink);
  }
  button.more {
    position: relative;
    cursor: help;
    font-size: 12px;
    padding: 1px 8px;
    border-radius: 999px;
  }
  .pop {
    display: none;
    position: absolute;
    left: 0;
    top: calc(100% + 4px);
    z-index: 3;
    width: max-content;
    max-width: 240px;
    white-space: normal;
    text-align: left;
    padding: 6px 10px;
    border-radius: 8px;
    background: var(--ink);
    color: var(--surface);
  }
  .more:hover .pop,
  .more:focus-visible .pop {
    display: block;
  }
  .foot {
    margin-top: auto;
    padding-top: 4px;
    display: grid;
    gap: 6px;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  .actions button {
    padding: 4px 12px;
  }
  .blocked {
    pointer-events: none;
  }
  .bar {
    height: 6px;
    border-radius: 3px;
    background: var(--surface-2);
    border: 1px solid var(--line);
    overflow: hidden;
  }
  .bar > div {
    height: 100%;
    background: var(--accent);
    transition: width 0.2s;
  }
  .empty {
    display: grid;
    justify-items: center;
    gap: 10px;
    padding: 40px 0;
  }
  .checklist {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(130px, 1fr));
    gap: 6px 12px;
  }
  .voices {
    display: grid;
    gap: 6px;
  }
  .engines {
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 6px 16px;
    margin: 4px 0 8px;
  }
  .voice-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  .voice-row select {
    flex: 1 1 120px;
    min-width: 0;
  }
  .voice-row .warn {
    color: var(--warn);
  }
  .license {
    max-height: min(50vh, 420px);
    overflow: auto;
    white-space: pre-wrap;
    font-size: 12px;
    line-height: 1.45;
    padding: 8px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--surface-2);
  }
</style>
