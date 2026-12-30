<script lang="ts">
  import { onMount } from "svelte";
  import { api, bytes, errorText, LOCAL_LANGUAGES, localKindOf, on, type DependencyCheck, type InstallProgress, type LocalKind, type LocalModelChoices, type ModelStatus, type VoiceSetupStatus } from "../api";
  import { langName, t } from "../i18n.svelte";
  import { app } from "../store.svelte";

  let { onhealth }: { onhealth: (overall: string) => void } = $props();

  let checks = $state<DependencyCheck[]>([]);
  let overall = $state("");
  let checking = $state(false);
  let checkedAt = $state("");
  let models = $state<ModelStatus[]>([]);
  let choices = $state<LocalModelChoices | null>(null);
  let selecting = $state(false);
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

  /** Makes an installed model the one live captions use for its language (applies to the next meeting). */
  async function select(m: ModelStatus) {
    if (!m.installed || selecting || downloading !== null || isChosen(m)) return;
    selecting = true;
    try {
      choices = await api.selectLocalModel(m.componentId);
      app.settings = await api.settings();
    } catch (e) {
      app.fail(e);
    } finally {
      selecting = false;
    }
  }

  async function download(which: string) {
    downloading = which;
    progress = null;
    downloadError = "";
    try {
      await api.downloadModel(which);
      await refreshModels();
    } catch (e) {
      const text = errorText(e);
      if (!text.toLowerCase().includes("cancel")) downloadError = t("Models.Error", text);
    } finally {
      downloading = null;
      progress = null;
    }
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
  ];

  const rows = $derived(models.length ? models : KNOWN);
  const sharedRows = $derived(rows.filter((m) => m.kind !== "LocalAsrModel" && m.kind !== "TranslationModel"));

  function localRows(language: string): ModelStatus[] {
    return rows.filter((m) => m.kind === "LocalAsrModel" && m.language === language);
  }

  function modelOfKind(language: string, kind: LocalKind): ModelStatus | undefined {
    return localRows(language).find((m) => localKindOf(m.componentId) === kind);
  }

  /** The three recognizer kinds the picker exposes, in the same order as the segmented control. */
  const PICKER_KINDS: LocalKind[] = ["standard", "streaming", "tinyasr"];

  function kindChoiceKey(kind: LocalKind): string {
    switch (kind) {
      case "standard": return "Models.Choice.Standard";
      case "streaming": return "Models.Choice.Streaming";
      case "tinyasr": return "Models.Choice.TinyAsr";
    }
  }
  function kindHelpKey(kind: LocalKind): string {
    return `${kindChoiceKey(kind)}.Help`;
  }
  function kindLicenseKey(kind: LocalKind): string {
    switch (kind) {
      case "standard": return "Models.Picker.License.Standard";
      case "streaming": return "Models.Picker.License.Streaming";
      case "tinyasr": return "Models.Picker.License.TinyAsr";
    }
  }

  /** The chosen model id of a language: stored choice, else the language's standard offline model. */
  function chosenId(language: string): string | undefined {
    return choices?.chosen[language] ?? modelOfKind(language, "standard")?.componentId;
  }

  function chosenKind(language: string): LocalKind {
    const id = chosenId(language);
    return id ? localKindOf(id) : "standard";
  }

  /** Expanded "详情" sections per language, hidden by default. */
  let expanded = $state<Record<string, boolean>>({});

  function isChosen(m: ModelStatus): boolean {
    return m.kind === "LocalAsrModel" && !!m.language && chosenId(m.language) === m.componentId;
  }

  /** The chosen model is missing and live captions use the language's other model meanwhile. */
  function standIn(m: ModelStatus): ModelStatus | null {
    if (!isChosen(m) || !m.language || !choices) return null;
    const active = choices.active[m.language];
    return active && active !== m.componentId ? (rows.find((r) => r.componentId === active && r.installed) ?? null) : null;
  }

  function role(m: ModelStatus): string {
    if (m.kind === "VadModel") return t("Models.Role.Vad");
    if (m.kind === "SpeakerModel") return t("Models.Role.Speaker");
    return m.language ? t("Models.Role.RealtimeLang", langName(m.language)) : t("Models.Role.Realtime");
  }

  /** Short status label under the chosen model. */
  function compactStatus(m: ModelStatus): string {
    if (downloading === m.componentId) {
      const pct = progress?.totalBytes ? Math.max(0, Math.min(100, Math.round((progress.completedBytes / progress.totalBytes) * 100))) : 0;
      return t("Models.Picker.Status.Downloading", String(pct));
    }
    if (!m.installed) return t("Models.Picker.Status.NeedDownload", bytes(m.totalBytes));
    if (m.updateAvailable) return t("Models.Picker.Status.Updating", bytes(m.totalBytes));
    if (m.verificationLevel === "Verified") return `${t("Models.Picker.Status.Ready")} · ${bytes(m.sizeBytes)}`;
    return t("Models.Picker.Status.OnDisk", bytes(m.sizeBytes));
  }

  async function pickKind(language: string, kind: LocalKind) {
    const m = modelOfKind(language, kind);
    if (!m) return;
    if (!m.installed) {
      await download(m.componentId);
      return;
    }
    if (isChosen(m)) return;
    await select(m);
  }

  function hasKind(language: string, kind: LocalKind): boolean {
    return !!modelOfKind(language, kind);
  }

  function recommendsStreaming(): boolean {
    return !!choices?.recommendStreaming;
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

  function tipKey(nameKey: string): string {
    return `${nameKey}.Tip`;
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
          {#if c.resolvedPath}<p class="mono faint">{c.resolvedPath}</p>{/if}
        </div>
      </div>
    {:else}
      <p class="muted pad">{checking ? t("Env.Msg.Checking") : t("Env.Msg.NotChecked")}</p>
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

  {#snippet languageRow(language: string)}
    {@const current = chosenKind(language)}
    {@const chosen = modelOfKind(language, current)}
    {@const other = chosen ? standIn(chosen) : null}
    {@const show = !!expanded[language]}
    <section class="lang-row card">
      <div class="lang-head">
        <strong class="lang-name">{langName(language)}</strong>
        <div class="segmented" role="radiogroup" aria-label={langName(language)}>
          {#each PICKER_KINDS as kind (kind)}
            {@const kindModel = modelOfKind(language, kind)}
            {@const active = current === kind && hasKind(language, kind)}
            {@const recommended = kind === "streaming" && recommendsStreaming()}
            <button
              class="seg"
              class:active
              disabled={!kindModel || selecting || downloading !== null}
              aria-pressed={active}
              title={kindModel ? t(tipKey(kindModel.nameKey)) : ""}
              onclick={() => pickKind(language, kind)}
            >
              <span class="seg-label">{t(kindChoiceKey(kind))}</span>
              {#if recommended}<span class="seg-tag" title={t("Models.Recommended.Tip")}>{t("Models.Picker.RecommendedTag")}</span>{/if}
            </button>
          {/each}
        </div>
      </div>

      {#if chosen}
        <p class="small muted help">{t(kindHelpKey(current))}</p>
        <div class="row small status-row">
          <span class="chip {chosen.verificationLevel === 'Verified' && !chosen.updateAvailable ? 'ok' : chosen.updateAvailable || !chosen.installed ? 'warn' : ''}">
            {compactStatus(chosen)}
          </span>
          {#if other}<span class="small remedy">{t("Models.Picker.StandIn", t(other.nameKey), t(kindChoiceKey(current)))}</span>{/if}
          <span class="spacer"></span>
          {#if downloading === chosen.componentId}
            <button onclick={() => api.cancelDownload()}>{t("Models.Picker.Action.Cancel")}</button>
          {:else if !chosen.installed}
            <button class="primary" disabled={downloading !== null} onclick={() => download(chosen.componentId)}>
              {downloadError ? t("Models.Picker.Action.Retry") : t("Models.Picker.Action.Download")}
            </button>
          {:else if chosen.updateAvailable}
            <button class="primary" title={t("Models.Update.Tip")} disabled={downloading !== null} onclick={() => download(chosen.componentId)}>
              {t("Models.Picker.Action.Update")}
            </button>
          {/if}
        </div>
        {#if downloading === chosen.componentId}
          <div class="bar"><div style="width: {progress?.totalBytes ? Math.round((progress.completedBytes / progress.totalBytes) * 100) : 0}%"></div></div>
        {/if}
      {/if}

      <button class="link details-toggle" onclick={() => (expanded[language] = !show)} aria-expanded={show}>
        {show ? t("Models.Picker.DetailsHide") : t("Models.Picker.Details")}
      </button>
      {#if show}
        <div class="details">
          {#each PICKER_KINDS as kind (kind)}
            {@const m = modelOfKind(language, kind)}
            {#if m}
              <div class="detail-line">
                <strong>{t(kindChoiceKey(kind))}</strong>
                <span class="small muted">{t(m.nameKey)} · {bytes(m.totalBytes)}</span>
                <p class="small muted">{t(kindLicenseKey(kind))}</p>
                {#if t(tipKey(m.nameKey)) !== tipKey(m.nameKey)}
                  <p class="small muted">{t(tipKey(m.nameKey))}</p>
                {/if}
              </div>
            {/if}
          {/each}
        </div>
      {/if}
    </section>
  {/snippet}

  {#snippet sharedCard(m: ModelStatus)}
    {@const tip = t(tipKey(m.nameKey))}
    <div class="card shared-card" title={tip === tipKey(m.nameKey) ? "" : tip}>
      <div class="row">
        <strong>{t(m.nameKey)}</strong>
        <span class="spacer"></span>
        {#if m.updateAvailable}<span class="chip warn">{t("Models.UpdateAvailable")}</span>{/if}
        <span class="chip {m.verificationLevel === 'Verified' ? 'ok' : ''}">
          {m.verificationLevel === "Verified"
            ? t("Models.Installed")
            : m.installed
              ? t("Models.DownloadedPendingRuntime")
              : t("Models.Missing")}
        </span>
      </div>
      <p class="small muted">
        {role(m)}{m.installed ? ` · ${bytes(m.sizeBytes)}` : m.totalBytes ? ` · ${bytes(m.totalBytes)}` : ""}
      </p>
      {#if downloading === m.componentId}
        <div class="bar"><div style="width: {progress?.totalBytes ? Math.round((progress.completedBytes / progress.totalBytes) * 100) : 0}%"></div></div>
        <div class="row small">
          <span>{progress ? t(progress.phaseKey) : t("Install.Preparing")}</span>
          {#if progress?.totalBytes}<span class="muted">{bytes(progress.completedBytes)} / {bytes(progress.totalBytes)}</span>{/if}
          <span class="spacer"></span>
          <button onclick={() => api.cancelDownload()}>{t("Models.Cancel")}</button>
        </div>
      {:else if m.verificationLevel !== "Verified"}
        <div class="row">
          <span class="spacer"></span>
          <button class="primary" disabled={downloading !== null} onclick={() => download(m.componentId)}>
            {downloadError ? t("Models.Retry") : t("Models.Download")}
          </button>
        </div>
      {:else if m.updateAvailable}
        <div class="row">
          <span class="spacer"></span>
          <button class="primary" title={t("Models.Update.Tip")} disabled={downloading !== null} onclick={() => download(m.componentId)}>
            {t("Models.Update")}
          </button>
        </div>
      {/if}
    </div>
  {/snippet}

  <h2>{t("Models.Title")}</h2>
  <p class="small muted">{t("Models.Picker.Hint")}</p>
  <div class="lang-list">
    {#each LOCAL_LANGUAGES as language (language)}
      {@render languageRow(language)}
    {/each}
  </div>
  <h3>{t("Models.Group.Shared")}</h3>
  <section class="models">
    {#each sharedRows as m (m.componentId)}
      {@render sharedCard(m)}
    {/each}
  </section>
  {#if downloadError}<p class="notice bad small">{downloadError}</p>{/if}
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
  .models {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
    gap: 12px;
  }
  .shared-card {
    padding: 14px 16px;
    display: grid;
    gap: 8px;
  }
  .lang-list {
    display: grid;
    gap: 8px;
    margin-bottom: 12px;
  }
  .lang-row {
    padding: 10px 14px 12px;
    display: grid;
    gap: 6px;
  }
  .lang-head {
    display: flex;
    align-items: center;
    gap: 14px;
    flex-wrap: wrap;
  }
  .lang-name {
    min-width: 56px;
    font-size: 15px;
  }
  .segmented {
    display: inline-flex;
    border: 1px solid var(--line);
    border-radius: 6px;
    overflow: hidden;
    background: var(--surface-2);
  }
  .seg {
    border: 0;
    background: transparent;
    padding: 6px 12px;
    color: inherit;
    cursor: pointer;
    font: inherit;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    border-right: 1px solid var(--line);
  }
  .seg:last-child {
    border-right: 0;
  }
  .seg:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .seg.active {
    background: var(--accent);
    color: var(--on-accent, white);
  }
  .seg-tag {
    font-size: 11px;
    padding: 1px 6px;
    border-radius: 999px;
    border: 1px solid var(--ok);
    color: var(--ok);
    background: color-mix(in srgb, var(--ok) 10%, transparent);
  }
  .seg.active .seg-tag {
    border-color: color-mix(in srgb, white 70%, transparent);
    color: color-mix(in srgb, white 90%, transparent);
    background: transparent;
  }
  .help {
    margin: 2px 0 0;
  }
  .status-row {
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .details-toggle {
    align-self: flex-start;
    background: transparent;
    border: 0;
    padding: 0;
    color: var(--accent);
    cursor: pointer;
    font: inherit;
    text-decoration: underline;
  }
  .details {
    border-top: 1px dashed var(--line);
    padding-top: 8px;
    margin-top: 4px;
    display: grid;
    gap: 10px;
  }
  .detail-line {
    display: grid;
    gap: 2px;
  }
  .chip.rec {
    color: var(--ok);
    border-color: var(--ok);
  }
  h3 {
    margin: 14px 0 8px;
    font-size: 14px;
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
</style>
