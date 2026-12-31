<script lang="ts">
  import { onMount } from "svelte";
  import { api, errorText, localLanguage, type DependencyCheck, type MarketModel, type VoiceSetupStatus } from "../api";
  import { langName, t } from "../i18n.svelte";
  import { groupByModel, type MarketFilter } from "../market";
  import { modelName, models } from "../models.svelte";
  import { app } from "../store.svelte";

  const checks = $derived(models.checks);
  const overall = $derived(models.overall);
  const checkedAt = $derived(models.checkedAt);
  let checking = $state(false);
  let copied = $state("");
  let voice = $state<VoiceSetupStatus | null>(null);
  let voiceBusy = $state(false);
  let voiceNote = $state("");

  async function recheck() {
    checking = true;
    try {
      await Promise.all([models.check(), models.refresh()]);
    } catch (e) {
      app.fail(e);
    } finally {
      checking = false;
    }
    await refreshVoice();
  }

  onMount(() => {
    recheck();
  });

  /** The market filter that fixes a failing environment row, or null when the row is not about a model. */
  function marketFor(c: DependencyCheck): Partial<MarketFilter> | null {
    if (c.skipped || c.status === "Ok") return null;
    if (c.kind === "LocalAsrModel") return models.filterFor(localLanguage(app.settings?.LocalRecognitionLanguage));
    if (c.kind === "VadModel" || c.kind === "SpeakerModel") return { type: "other" };
    if (c.kind === "TranslationApi" && localTranslation) return { type: "translation" };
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
    const statuses = await api.modelStatus().catch(() => []);
    const lines = [
      `KikuCaption ${app.version}`,
      `${t("Env.Title")}: ${overall} @ ${checkedAt}`,
      ...checks.map((c) => `- ${c.kind}: ${c.status}${c.skipped ? " (skipped)" : ""} ${c.messageCode ?? ""} ${c.detail ?? ""}`.trim()),
      ...statuses.map((m) => `- model ${m.componentId}: ${m.installed ? "installed" : "missing"} ${m.verificationLevel}`),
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

  const localTranslation = $derived(app.settings?.TranslationEngine === "Local");
  const windowsTtsOn = $derived(app.settings?.TtsEngine === "Windows" || Object.values(app.settings?.TtsEngines ?? {}).includes("Windows"));
  const ttsModelOn = $derived(app.settings?.TtsEngine === "TtsModel" || Object.values(app.settings?.TtsEngines ?? {}).includes("TtsModel"));
  const windowsTts = $derived(models.models.find((m) => m.id === "windows-system-voices"));
  const supertonic = $derived(models.models.find((m) => m.id === "supertonic-3" && m.installed));
  /** One row per model in use, with every language that uses it. */
  const captionRows = $derived(groupByModel(models.available));
  const translations = $derived(models.models.filter((m) => m.kind === "translation" && m.installed));
  const SHARED = [
    { kind: "vad", key: "Market.Kind.Vad" },
    { kind: "speaker", key: "Market.Kind.Speaker" },
  ];

  function sharedModel(kind: string): MarketModel | undefined {
    const all = models.models.filter((m) => m.kind === kind && !m.needsNewerApp);
    return all.find((m) => m.installed) ?? all[0];
  }

  /** Status chip of a model shown on the page: text and colour class. */
  function chip(m: MarketModel | undefined, installed = !!m?.installed): { text: string; cls: string } {
    if (m && models.downloading === m.id) return { text: t("Models.Picker.Status.Downloading", String(models.percent)), cls: "" };
    if (!installed) return { text: t("Market.Chip.Missing"), cls: "bad" };
    if (m?.updateAvailable) return { text: t("Models.UpdateAvailable"), cls: "warn" };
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
          {#if marketFor(c)}
            <button class="small-btn" onclick={() => models.open(marketFor(c) ?? {})}>{t("Market.Fix")}</button>
          {/if}
          {#if c.resolvedPath}<p class="mono faint">{c.resolvedPath}</p>{/if}
        </div>
      </div>
    {:else}
      <p class="muted pad">{checking ? t("Env.Msg.Checking") : t("Env.Msg.NotChecked")}</p>
    {/each}
  </section>

  {#snippet currentRow(label: string, m: MarketModel | undefined, note: string, filter: Partial<MarketFilter>)}
    {@const c = chip(m)}
    <div class="cur-row">
      <strong>{label}</strong>
      <div>
        <span>{m ? modelName(m) : "—"}</span>
        {#if note}<p class="small muted">{note}</p>{/if}
      </div>
      <span class="chip {c.cls}">{c.text}</span>
      <button onclick={() => models.open(filter)}>{t(m?.installed ? "Market.Change" : "Market.Action.Download")}</button>
    </div>
  {/snippet}

  <div class="row">
    <h2>{t("Market.Section")}</h2>
    <span class="spacer"></span>
    {#if captionRows.length}<button class="primary" onclick={() => models.open()}>{t("Market.Open")}</button>{/if}
  </div>
  <p class="small muted">{t("Market.SectionHint")}</p>
  <section class="card list">
    {#each captionRows as row (row.id)}
      {@const c = chip(models.find(row.id), true)}
      <div class="cur-row">
        <strong>{t("Market.Row.CaptionsAll")}</strong>
        <div>
          <span>{models.nameOf(row.id)}</span>
          <div class="langs">
            {#each row.codes as code (code)}<span class="chip">{langName(code)}</span>{/each}
          </div>
        </div>
        <span class="chip {c.cls}">{c.text}</span>
        <button onclick={() => models.open({ type: "asr", language: row.codes.length === 1 ? row.codes[0] : "" })}>{t("Market.Change")}</button>
      </div>
    {:else}
      <div class="row pad empty">
        <span class="muted">{models.loaded ? t("Market.NoCaptions") : t("Common.Loading")}</span>
        <span class="spacer"></span>
        <button class="primary" onclick={() => models.open()}>{t("Market.Open")}</button>
      </div>
    {/each}
    {#each translations as m (m.id)}
      {@render currentRow(t("Market.Row.Translation"), m, localTranslation ? "" : t("Market.Row.TranslationIdle"), { type: "translation" })}
    {/each}
    {#if windowsTtsOn}
      {@render currentRow(t("Market.Kind.Tts"), windowsTts, "", { type: "tts" })}
    {/if}
    {#if supertonic}
      {@render currentRow(t("Models.Supertonic3"), supertonic, ttsModelOn ? t("Market.Chip.Synthetic") : t("Market.Row.TtsIdle"), { type: "tts" })}
    {/if}
    {#each SHARED as s (s.kind)}
      {@render currentRow(t(s.key), sharedModel(s.kind), "", { type: "other" })}
    {/each}
  </section>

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
    grid-template-columns: minmax(120px, 10em) 1fr auto auto;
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
  .empty {
    border-bottom: 1px solid var(--line);
  }
  .cur-row button {
    justify-self: end;
  }
  .langs {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-top: 4px;
  }
  .small-btn {
    margin-top: 6px;
    font-size: 12px;
    padding: 3px 10px;
  }
</style>
