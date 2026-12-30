<script lang="ts">
  import { onMount } from "svelte";
  import { api, bytes, errorText, LOCAL_LANGUAGES, localKindOf, on, type DependencyCheck, type InstallProgress, type LocalKind, type LocalModelChoices, type ModelStatus, type VoiceSetupStatus } from "../api";
  import { langName, t } from "../i18n.svelte";
  import { app } from "../store.svelte";
  import ModelMarket, { type MarketTab } from "../components/ModelMarket.svelte";

  let { onhealth }: { onhealth: (overall: string) => void } = $props();

  let checks = $state<DependencyCheck[]>([]);
  let overall = $state("");
  let checking = $state(false);
  let checkedAt = $state("");
  let models = $state<ModelStatus[]>([]);
  let choices = $state<LocalModelChoices | null>(null);
  let selecting = $state(false);
  let marketOpen = $state(false);
  let marketTab = $state<MarketTab>("ja");
  let downloading = $state<string | null>(null);
  let progress = $state<InstallProgress | null>(null);
  let downloadError = $state("");
  let copied = $state("");
  let voice = $state<VoiceSetupStatus | null>(null);
  let voiceBusy = $state(false);
  let voiceNote = $state("");

  async function recheck() {
    checking = true;
    try {
      const r = await api.environment();
      checks = r.checks;
      overall = r.overall;
      checkedAt = new Date().toLocaleTimeString();
      onhealth(r.overall);
      await refreshModels();
    } catch (e) {
      app.fail(e);
    } finally {
      checking = false;
    }
    await refreshVoice();
  }

  onMount(() => {
    recheck();
    return on("model-progress", (p) => {
      if (p.which === downloading) progress = p.progress;
    });
  });

  async function refreshModels() {
    models = await api.modelStatus();
    try {
      choices = await api.localModelChoices();
    } catch {
      choices = null;
    }
  }

  /** Makes an installed recognition model the one its language uses (applies to the next meeting). */
  async function select(m: ModelStatus) {
    if (!m.installed || selecting || downloading !== null) return;
    selecting = true;
    downloadError = "";
    try {
      choices = await api.selectLocalModel(m.componentId);
      app.settings = await api.settings();
    } catch (e) {
      downloadError = errorText(e);
    } finally {
      selecting = false;
    }
    await recheck();
  }

  async function download(which: string) {
    downloading = which;
    progress = null;
    downloadError = "";
    try {
      await api.downloadModel(which);
    } catch (e) {
      const text = errorText(e);
      if (!text.toLowerCase().includes("cancel")) downloadError = t("Models.Error", text);
    } finally {
      downloading = null;
      progress = null;
    }
    await recheck();
  }

  async function uninstall(m: ModelStatus) {
    if (!confirm(t("Market.UninstallConfirm", t(m.nameKey), bytes(m.sizeBytes)))) return;
    selecting = true;
    downloadError = "";
    try {
      await api.uninstallModel(m.componentId);
    } catch (e) {
      downloadError = errorText(e);
    } finally {
      selecting = false;
    }
    await recheck();
  }

  function openMarket(tab?: MarketTab) {
    marketTab = tab ?? currentLanguageTab();
    downloadError = "";
    marketOpen = true;
  }

  function currentLanguageTab(): MarketTab {
    const l = (app.settings?.LocalRecognitionLanguage ?? "ja").toLowerCase().slice(0, 2);
    return l === "en" || l === "zh" ? l : "ja";
  }

  /** The market tab that fixes a failing environment row, or null when the row is not about a model. */
  function marketTabFor(c: DependencyCheck): MarketTab | null {
    if (c.skipped || c.status === "Ok") return null;
    if (c.kind === "LocalAsrModel") return currentLanguageTab();
    if (c.kind === "VadModel" || c.kind === "SpeakerModel") return "shared";
    if (c.kind === "TranslationApi" && localTranslation) return "translation";
    return null;
  }

  function message(c: DependencyCheck): string {
    if (!c.messageCode) return c.detail ?? "";
    return t(c.messageCode, c.detail ?? "");
  }

  function remedy(c: DependencyCheck): string {
    if (!c.messageCode || c.status === "Ok" || c.skipped) return "";
    const key = c.messageCode.replace(/^EnvMsg\./, "EnvRem.");
    const text = t(key);
    return text === key ? "" : text;
  }

  function statusClass(c: DependencyCheck) {
    if (c.skipped) return "";
    return c.status === "Ok" ? "ok" : c.status === "Warning" ? "warn" : "bad";
  }

  async function copyDiagnostics() {
    const lines = [
      `KikuCaption ${app.version}`,
      `${t("Env.Title")}: ${overall} @ ${checkedAt}`,
      ...checks.map((c) => `- ${c.kind}: ${c.status}${c.skipped ? " (skipped)" : ""} ${c.messageCode ?? ""} ${c.detail ?? ""}`.trim()),
      ...models.map((m) => `- model ${m.componentId}: ${m.installed ? "installed" : "missing"} ${m.verificationLevel}`),
    ];
    try {
      // Paths are left out on purpose: they can contain the user name.
      await navigator.clipboard.writeText(lines.join("\n"));
      copied = t("Env.Copied");
    } catch {
      copied = t("Env.CopyFailed");
    }
    setTimeout(() => (copied = ""), 4000);
  }

  const KNOWN: ModelStatus[] = [
    { componentId: "parakeet-tdt_ctc-0.6b-ja", kind: "LocalAsrModel", nameKey: "Models.ParakeetJa", installed: false, sizeBytes: 0, totalBytes: 655_571_161, path: null, verificationLevel: "None", language: "ja", streaming: false },
    { componentId: "nemotron-3.5-asr-streaming-0.6b-560ms", kind: "LocalAsrModel", nameKey: "Models.NemotronJa", installed: false, sizeBytes: 0, totalBytes: 682_215_356, path: null, verificationLevel: "None", language: "ja", streaming: true },
    { componentId: "tinyasr-ja", kind: "LocalAsrModel", nameKey: "Models.TinyAsrJa", installed: false, sizeBytes: 0, totalBytes: 45_506_269, path: null, verificationLevel: "None", language: "ja", streaming: false },
    { componentId: "parakeet-tdt-0.6b-v3", kind: "LocalAsrModel", nameKey: "Models.ParakeetEn", installed: false, sizeBytes: 0, totalBytes: 671_724_799, path: null, verificationLevel: "None", language: "en", streaming: false },
    { componentId: "nemotron-speech-streaming-en-0.6b-560ms", kind: "LocalAsrModel", nameKey: "Models.NemotronEn", installed: false, sizeBytes: 0, totalBytes: 661_919_416, path: null, verificationLevel: "None", language: "en", streaming: true },
    { componentId: "tinyasr-en-ru-uk", kind: "LocalAsrModel", nameKey: "Models.TinyAsrEn", installed: false, sizeBytes: 0, totalBytes: 40_461_808, path: null, verificationLevel: "None", language: "en", streaming: false },
    { componentId: "x-asr-zh-en", kind: "LocalAsrModel", nameKey: "Models.XasrZh", installed: false, sizeBytes: 0, totalBytes: 175_693_762, path: null, verificationLevel: "None", language: "zh", streaming: false },
    { componentId: "x-asr-zh-en-streaming-160ms", kind: "LocalAsrModel", nameKey: "Models.XasrZhStreaming", installed: false, sizeBytes: 0, totalBytes: 169_227_953, path: null, verificationLevel: "None", language: "zh", streaming: true },
    { componentId: "tinyasr-zh", kind: "LocalAsrModel", nameKey: "Models.TinyAsrZh", installed: false, sizeBytes: 0, totalBytes: 52_056_506, path: null, verificationLevel: "None", language: "zh", streaming: false },
    { componentId: "silero-vad", kind: "VadModel", nameKey: "Models.SileroVad", installed: false, sizeBytes: 0, totalBytes: 643_854, path: null, verificationLevel: "None" },
    { componentId: "speaker-campplus", kind: "SpeakerModel", nameKey: "Models.SpeakerCampplus", installed: false, sizeBytes: 0, totalBytes: 28_281_139, path: null, verificationLevel: "None" },
    { componentId: "m2m100-418m", kind: "TranslationModel", nameKey: "Models.M2m100", installed: false, sizeBytes: 0, totalBytes: 636_184_903, path: null, verificationLevel: "None" },
  ];

  const rows = $derived(models.length ? models : KNOWN);
  const localTranslation = $derived(app.settings?.TranslationEngine === "Local");

  /** The chosen model id of a language: stored choice, else the language's standard offline model. */
  function chosenModel(language: string): ModelStatus | undefined {
    const id = choices?.chosen[language];
    const own = rows.filter((m) => m.kind === "LocalAsrModel" && m.language === language);
    return (id ? own.find((m) => m.componentId === id) : undefined) ?? own.find((m) => localKindOf(m.componentId) === "standard");
  }

  /** The chosen model is missing and live captions use the language's other installed model meanwhile. */
  function standIn(language: string): ModelStatus | null {
    const chosen = chosenModel(language);
    const active = choices?.active[language];
    if (!chosen || !active || active === chosen.componentId) return null;
    return rows.find((r) => r.componentId === active && r.installed) ?? null;
  }

  function kindLabel(m: ModelStatus): string {
    const k: LocalKind = localKindOf(m.componentId);
    return t(k === "standard" ? "Models.Choice.Standard" : k === "streaming" ? "Models.Choice.Streaming" : "Models.Choice.TinyAsr");
  }

  function pct(): number {
    return progress?.totalBytes ? Math.max(0, Math.min(100, Math.round((progress.completedBytes / progress.totalBytes) * 100))) : 0;
  }

  /** Status chip of a model shown on the page: text and colour class. */
  function chip(m: ModelStatus): { text: string; cls: string } {
    if (downloading === m.componentId) return { text: t("Models.Picker.Status.Downloading", String(pct())), cls: "" };
    if (!m.installed) return { text: t("Market.Chip.Missing"), cls: "bad" };
    if (m.updateAvailable) return { text: t("Models.UpdateAvailable"), cls: "warn" };
    return { text: t("Models.Picker.Status.Ready"), cls: "ok" };
  }

  async function refreshVoice() {
    try {
      voice = await api.voiceSetupStatus();
    } catch (e) {
      voice = null;
      voiceNote = errorText(e);
    }
  }

  function providerText(code: string | null): string {
    if (!code) return t("Voice.Provider.Ready");
    const key = `Voice.Provider.${code}`;
    const text = t(key);
    return text === key ? code : text;
  }

  async function installCable() {
    voiceBusy = true;
    voiceNote = "";
    try {
      await api.voiceInstallVbcable();
      await api.voiceSetInstalled(true);
      app.settings = await api.settings();
      await refreshVoice();
      voiceNote = t("Voice.InstallLaunched");
    } catch (e) {
      voiceNote = errorText(e);
    } finally {
      voiceBusy = false;
    }
  }

  async function useExistingCable() {
    voiceBusy = true;
    voiceNote = "";
    try {
      await api.voiceSetInstalled(true);
      app.settings = await api.settings();
      await refreshVoice();
    } catch (e) {
      voiceNote = errorText(e);
    } finally {
      voiceBusy = false;
    }
  }

  async function setVoiceEnabled(enabled: boolean) {
    voiceBusy = true;
    voiceNote = "";
    try {
      app.voice = enabled ? await api.voiceEnable() : await api.voiceDisable();
      app.settings = await api.settings();
      await refreshVoice();
    } catch (e) {
      voiceNote = errorText(e);
      await refreshVoice();
    } finally {
      voiceBusy = false;
    }
  }

  async function uninstallVoice() {
    if (!confirm(t("Voice.UninstallConfirm"))) return;
    voiceBusy = true;
    voiceNote = "";
    try {
      await api.voiceSetInstalled(false);
      app.voice = null;
      app.settings = await api.settings();
      await refreshVoice();
      voiceNote = t("Voice.Uninstalled");
    } catch (e) {
      voiceNote = errorText(e);
    } finally {
      voiceBusy = false;
    }
  }

</script>

<div class="page">
  <div class="row">
    <h1>{t("Env.Title")}</h1>
    {#if overall}
      <span class="chip {overall === 'Ok' ? 'ok' : overall === 'Warning' ? 'warn' : 'bad'}">{t("Env.Overall." + overall)}</span>
    {/if}
    <span class="spacer"></span>
    {#if checkedAt}<span class="small faint">{t("Env.LastChecked", checkedAt)}</span>{/if}
    <button onclick={copyDiagnostics} disabled={!checks.length}>{t("Env.CopyDiagnostics")}</button>
    <button class="primary" onclick={recheck} disabled={checking}>{checking ? t("Env.Health.Checking") : t("Env.Recheck")}</button>
  </div>
  {#if copied}<p class="notice ok small">{copied}</p>{/if}

  <section class="card list">
    {#each checks as c (c.kind)}
      <div class="check-row">
        <span class="chip {statusClass(c)}">{c.skipped ? t("Env.Status.Skipped") : t("Env.Status." + c.status)}</span>
        <div>
          <strong>{t("Env.Dep." + c.kind)}</strong>
          <p class="small">{message(c)}</p>
          {#if remedy(c)}<p class="small remedy">{remedy(c)}</p>{/if}
          {#if marketTabFor(c)}
            <button class="small-btn" onclick={() => openMarket(marketTabFor(c) ?? undefined)}>{t("Market.Fix")}</button>
          {/if}
          {#if c.resolvedPath}<p class="mono faint">{c.resolvedPath}</p>{/if}
        </div>
      </div>
    {:else}
      <p class="muted pad">{checking ? t("Env.Msg.Checking") : t("Env.Msg.NotChecked")}</p>
    {/each}
  </section>

  {#snippet currentRow(label: string, m: ModelStatus | undefined, detail: string, note: string, tab: MarketTab)}
    <div class="cur-row">
      <strong>{label}</strong>
      <div>
        <span>{detail}</span>
        {#if note}<p class="small remedy">{note}</p>{/if}
      </div>
      {#if m}
        {@const c = chip(m)}
        <span class="chip {c.cls}">{c.text}</span>
      {:else}
        <span></span>
      {/if}
      <button onclick={() => openMarket(tab)}>{t("Market.Change")}</button>
    </div>
  {/snippet}

  <div class="row">
    <h2>{t("Market.Section")}</h2>
    <span class="spacer"></span>
    <button class="primary" onclick={() => openMarket()}>{t("Market.Open")}</button>
  </div>
  <p class="small muted">{t("Market.SectionHint")}</p>
  <section class="card list">
    {#each LOCAL_LANGUAGES as language (language)}
      {@const m = chosenModel(language)}
      {@const other = standIn(language)}
      {@render currentRow(
        t("Market.Row.Captions", t(`Market.Lang.${language}`)),
        m,
        m ? `${kindLabel(m)} · ${t(m.nameKey)}` : "",
        m && !m.installed ? (other ? t("Models.Picker.StandIn", t(other.nameKey), kindLabel(m)) : t("Market.ChosenMissing")) : "",
        language as MarketTab,
      )}
    {/each}
    {#if localTranslation}
      {@const mt = rows.find((r) => r.kind === "TranslationModel")}
      {@render currentRow(t("Market.Row.Translation"), mt, mt ? t(mt.nameKey) : "", mt && !mt.installed ? t("Market.TranslationMissing") : "", "translation")}
    {:else}
      {@render currentRow(t("Market.Row.Translation"), undefined, t("Market.Row.TranslationApi"), "", "translation")}
    {/if}
    {#each rows.filter((r) => r.kind === "VadModel" || r.kind === "SpeakerModel") as m (m.componentId)}
      {@render currentRow(m.kind === "VadModel" ? t("Market.Kind.Vad") : t("Market.Kind.Speaker"), m, t(m.nameKey), "", "shared")}
    {/each}
  </section>
  {#if downloadError && !marketOpen}<p class="notice bad small">{downloadError}</p>{/if}

  <h2>{t("Voice.Title")}</h2>
  <section class="card voice">
    <p class="small muted">{t("Voice.EnvHint")}</p>
    <p class="small muted">{t("Voice.Privacy")}</p>
    {#if voice}
      <div class="check-row">
        <span class="chip {voice.vbCableInstalled ? 'ok' : 'warn'}">{voice.vbCableInstalled ? t("Env.Status.Ok") : t("Env.Status.Missing")}</span>
        <div>
          <strong>{t("Voice.VbCable")}</strong>
          <p class="small">{voice.vbCableInstalled ? t("Voice.VbCable.Present", voice.vbCableDeviceName ?? "CABLE Input") : t("Voice.VbCable.Missing")}</p>
        </div>
      </div>
      <div class="check-row">
        <span class="chip {voice.cableOutputPresent ? 'ok' : 'warn'}">{voice.cableOutputPresent ? t("Env.Status.Ok") : t("Env.Status.Missing")}</span>
        <div>
          <strong>{t("Voice.CableOutput")}</strong>
          <p class="small">{voice.cableOutputPresent ? t("Voice.CableOutput.Present") : t("Voice.CableOutput.Missing")}</p>
        </div>
      </div>
      <div class="check-row">
        <span class="chip {voice.providerReady ? 'ok' : 'warn'}">{voice.providerReady ? t("Env.Status.Ok") : t("Env.Status.Warning")}</span>
        <div>
          <strong>{t("Voice.Provider")}</strong>
          <p class="small">{providerText(voice.providerMessage)}</p>
        </div>
      </div>
      <div class="voice-actions">
        {#if !voice.vbCableInstalled}
          <button class="primary" disabled={voiceBusy} onclick={installCable}>{voiceBusy ? t("Voice.Installing") : t("Voice.Install")}</button>
        {:else if !voice.installed}
          <button class="primary" disabled={voiceBusy} onclick={useExistingCable}>{t("Voice.UseExisting")}</button>
          <button disabled={voiceBusy} onclick={installCable}>{t("Voice.Install")}</button>
        {/if}
        <label class="check" title={voice.installed ? "" : t("Voice.NotInstalledToggle")}>
          <input type="checkbox" checked={voice.enabled} disabled={!voice.installed || voiceBusy} onchange={(e) => setVoiceEnabled(e.currentTarget.checked)} />
          {t("Voice.Enable")}
        </label>
        {#if !voice.installed}<span class="small muted">{t("Voice.NotInstalledToggle")}</span>{/if}
        {#if voice.installed}<button class="danger" disabled={voiceBusy} onclick={uninstallVoice}>{t("Voice.Uninstall")}</button>{/if}
        <button disabled={voiceBusy} onclick={refreshVoice}>{t("Voice.Refresh")}</button>
      </div>
    {:else}
      <p class="small muted">{t("Common.Loading")}</p>
    {/if}
    {#if voiceNote}<p class="notice small">{voiceNote}</p>{/if}
  </section>

</div>

{#if marketOpen}
  <ModelMarket
    bind:tab={marketTab}
    models={rows}
    {choices}
    {checks}
    {localTranslation}
    {downloading}
    {progress}
    busy={selecting}
    error={downloadError}
    ondownload={(m) => download(m.componentId)}
    oncancel={() => api.cancelDownload()}
    onselect={select}
    onuninstall={uninstall}
    onclose={() => (marketOpen = false)}
  />
{/if}

<style>
  .list {
    padding: 4px 0;
  }
  .pad {
    padding: 12px 16px;
  }
  .check-row {
    display: grid;
    grid-template-columns: 76px 1fr;
    gap: 12px;
    padding: 10px 16px;
    border-bottom: 1px solid var(--line);
  }
  .check-row:last-child {
    border-bottom: 0;
  }
  .voice {
    padding: 14px 16px;
    display: grid;
    gap: 8px;
    margin-bottom: 8px;
  }
  .voice-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    align-items: center;
  }
  .check-row .chip {
    justify-content: center;
    align-self: start;
    margin-top: 2px;
  }
  .remedy {
    color: var(--warn);
  }
  .cur-row {
    display: grid;
    grid-template-columns: 120px 1fr auto auto;
    gap: 12px;
    align-items: center;
    padding: 9px 16px;
    border-bottom: 1px solid var(--line);
  }
  .cur-row:last-child {
    border-bottom: 0;
  }
  .cur-row p {
    margin: 2px 0 0;
  }
  .small-btn {
    margin-top: 6px;
    font-size: 12px;
    padding: 3px 10px;
  }
</style>
