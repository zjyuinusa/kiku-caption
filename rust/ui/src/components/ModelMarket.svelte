<script lang="ts" module>
  /** Market tabs: one per local caption language, then translation and the shared components. */
  export type MarketTab = "ja" | "en" | "zh" | "translation" | "shared";
</script>

<script lang="ts">
  import { bytes, localKindOf, type DependencyCheck, type InstallProgress, type LocalKind, type LocalModelChoices, type ModelStatus } from "../api";
  import { t } from "../i18n.svelte";
  import Modal from "./Modal.svelte";

  let {
    tab = $bindable("ja"),
    models,
    choices,
    checks,
    localTranslation,
    downloading,
    progress,
    busy,
    error,
    ondownload,
    oncancel,
    onselect,
    onuninstall,
    onclose,
  }: {
    tab?: MarketTab;
    models: ModelStatus[];
    choices: LocalModelChoices | null;
    checks: DependencyCheck[];
    localTranslation: boolean;
    downloading: string | null;
    progress: InstallProgress | null;
    busy: boolean;
    error: string;
    ondownload: (m: ModelStatus) => void;
    oncancel: () => void;
    onselect: (m: ModelStatus) => void;
    onuninstall: (m: ModelStatus) => void;
    onclose: () => void;
  } = $props();

  const TABS: MarketTab[] = ["ja", "en", "zh", "translation", "shared"];
  const KIND_ORDER: LocalKind[] = ["standard", "streaming", "tinyasr"];

  function tabLabel(x: MarketTab): string {
    if (x === "translation") return t("Market.Tab.Translation");
    if (x === "shared") return t("Market.Tab.Shared");
    return t(`Market.Lang.${x}`);
  }

  const visible = $derived.by(() => {
    if (tab === "translation") return models.filter((m) => m.kind === "TranslationModel");
    if (tab === "shared") return models.filter((m) => m.kind === "VadModel" || m.kind === "SpeakerModel");
    return models
      .filter((m) => m.kind === "LocalAsrModel" && m.language === tab)
      .sort((a, b) => KIND_ORDER.indexOf(localKindOf(a.componentId)) - KIND_ORDER.indexOf(localKindOf(b.componentId)));
  });

  // ---- environment facts the market reacts to ---------------------------------------------------

  const runtimeCheck = $derived(checks.find((c) => c.kind === "SherpaRuntime"));
  const runtimeMissing = $derived(!!runtimeCheck && !runtimeCheck.skipped && runtimeCheck.status !== "Ok");
  const diskCheck = $derived(checks.find((c) => c.kind === "DiskSpace"));
  /** Free space in bytes from the disk check (`"12.3 GB"`), or null when unknown. */
  const freeBytes = $derived.by(() => {
    const n = parseFloat(diskCheck?.detail ?? "");
    return Number.isFinite(n) ? n * 1024 ** 3 : null;
  });
  const cpu = $derived(choices?.cpu ?? null);

  /** The kind this computer suits best: streaming on a strong CPU, light on a weak one. */
  const suggestedKind = $derived.by((): LocalKind => {
    if (choices?.recommendStreaming) return "streaming";
    if (cpu && cpu.physicalCores <= 4 && !cpu.vnni) return "tinyasr";
    return "standard";
  });

  function kindLabel(m: ModelStatus): string {
    if (m.kind === "LocalAsrModel") {
      const k = localKindOf(m.componentId);
      return t(k === "standard" ? "Models.Choice.Standard" : k === "streaming" ? "Models.Choice.Streaming" : "Models.Choice.TinyAsr");
    }
    if (m.kind === "TranslationModel") return t("Market.Kind.Translation");
    if (m.kind === "VadModel") return t("Market.Kind.Vad");
    return t("Market.Kind.Speaker");
  }

  /** One plain sentence per model; the technical details stay in the tooltip. */
  function help(m: ModelStatus): string {
    if (m.kind === "LocalAsrModel") {
      const k = localKindOf(m.componentId);
      return t(`${k === "standard" ? "Models.Choice.Standard" : k === "streaming" ? "Models.Choice.Streaming" : "Models.Choice.TinyAsr"}.Help`);
    }
    return t(m.kind === "TranslationModel" ? "Market.Help.Translation" : m.kind === "VadModel" ? "Market.Help.Vad" : "Market.Help.Speaker");
  }

  function techTip(m: ModelStatus): string {
    const tip = t(`${m.nameKey}.Tip`);
    return tip === `${m.nameKey}.Tip` ? "" : tip;
  }

  function isCurrent(m: ModelStatus): boolean {
    if (m.kind === "LocalAsrModel") return !!m.language && choices?.chosen[m.language] === m.componentId;
    if (m.kind === "TranslationModel") return localTranslation;
    return m.installed;
  }

  function recommended(m: ModelStatus): boolean {
    return m.kind === "LocalAsrModel" && localKindOf(m.componentId) === suggestedKind;
  }

  function recommendReason(): string {
    if (suggestedKind === "streaming") return t("Market.Why.Streaming", String(cpu?.physicalCores ?? "?"));
    if (suggestedKind === "tinyasr") return t("Market.Why.Light", String(cpu?.physicalCores ?? "?"));
    return t("Market.Why.Standard");
  }

  function lowDisk(m: ModelStatus): boolean {
    return !m.installed && freeBytes !== null && m.totalBytes > freeBytes - 1024 ** 3;
  }

  /** Why "uninstall" is not offered, or "" when it is. */
  function uninstallBlock(m: ModelStatus): string {
    if (m.kind === "VadModel") return t("Market.Block.Required");
    if (m.kind === "LocalAsrModel" && isCurrent(m)) return t("Market.Block.InUse");
    if (m.kind === "TranslationModel" && localTranslation) return t("Market.Block.TranslationInUse");
    return "";
  }

  function pct(): number {
    return progress?.totalBytes ? Math.max(0, Math.min(100, Math.round((progress.completedBytes / progress.totalBytes) * 100))) : 0;
  }
</script>

<Modal title={t("Market.Title")} width={720} {onclose}>
  {#snippet actions()}
    <button onclick={onclose}>{t("Market.Close")}</button>
  {/snippet}
  <div class="facts small">
    {#if cpu}<span>{t("Market.Fact.Cpu", String(cpu.physicalCores), String(cpu.logicalCores))}{cpu.vnni ? " · VNNI" : ""}</span>{/if}
    {#if diskCheck}<span class:warn={diskCheck.status !== "Ok"}>{t("Market.Fact.Disk", diskCheck.detail ?? "?")}</span>{/if}
    <span class:warn={runtimeMissing}>{runtimeMissing ? t("Market.Fact.RuntimeMissing") : t("Market.Fact.RuntimeOk")}</span>
  </div>
  {#if runtimeMissing}<p class="notice bad small">{t("Market.RuntimeMissing")}</p>{/if}

  <div class="tabs" role="tablist">
    {#each TABS as x (x)}
      <button role="tab" class="tab" class:active={tab === x} aria-selected={tab === x} onclick={() => (tab = x)}>{tabLabel(x)}</button>
    {/each}
  </div>

  {#if tab !== "translation" && tab !== "shared"}
    <p class="small muted">{t("Market.Hint.Language", t(`Market.Lang.${tab}`))} {recommendReason()}</p>
  {:else if tab === "translation"}
    <p class="small muted">{localTranslation ? t("Market.Hint.TranslationLocal") : t("Market.Hint.TranslationApi")}</p>
  {:else}
    <p class="small muted">{t("Market.Hint.Shared")}</p>
  {/if}

  <div class="list">
    {#each visible as m (m.componentId)}
      {@const current = isCurrent(m)}
      {@const block = uninstallBlock(m)}
      <div class="item" class:current title={techTip(m)}>
        <div class="head">
          <strong>{kindLabel(m)}</strong>
          <span class="muted">{t(m.nameKey)}</span>
          <span class="spacer"></span>
          {#if recommended(m)}<span class="chip ok">{t("Models.Picker.RecommendedTag")}</span>{/if}
          {#if current && (m.kind === "LocalAsrModel" || m.kind === "TranslationModel")}<span class="chip accent">{t("Market.Current")}</span>{/if}
          {#if m.updateAvailable}<span class="chip warn">{t("Models.UpdateAvailable")}</span>{/if}
          <span class="chip {m.installed ? 'ok' : ''}">{m.installed ? t("Market.Installed", bytes(m.sizeBytes)) : t("Market.NotInstalled", bytes(m.totalBytes))}</span>
        </div>
        {#if help(m)}<p class="small muted">{help(m)}</p>{/if}

        {#if downloading === m.componentId}
          <div class="bar"><div style="width: {pct()}%"></div></div>
          <div class="actions small">
            <span>{progress ? t(progress.phaseKey) : t("Install.Preparing")} {pct()}%</span>
            {#if progress?.totalBytes}<span class="muted">{bytes(progress.completedBytes)} / {bytes(progress.totalBytes)}</span>{/if}
            <span class="spacer"></span>
            <button onclick={oncancel}>{t("Models.Picker.Action.Cancel")}</button>
          </div>
        {:else}
          <div class="actions">
            {#if lowDisk(m)}<span class="small remedy">{t("Market.LowDisk")}</span>{/if}
            {#if current && m.kind === "LocalAsrModel" && !m.installed}<span class="small remedy">{t("Market.ChosenMissingHere")}</span>{/if}
            <span class="spacer"></span>
            {#if !m.installed}
              <button class="primary" disabled={downloading !== null || busy || lowDisk(m)} onclick={() => ondownload(m)}>{t("Market.Action.Download")}</button>
            {:else}
              {#if m.updateAvailable}
                <button disabled={downloading !== null || busy} title={t("Models.Update.Tip")} onclick={() => ondownload(m)}>{t("Market.Action.Update")}</button>
              {/if}
              {#if m.kind === "LocalAsrModel" && !current}
                <button class="primary" disabled={downloading !== null || busy} onclick={() => onselect(m)}>{t("Market.Action.Select")}</button>
              {/if}
              <button class="danger" disabled={!!block || downloading !== null || busy} title={block} onclick={() => onuninstall(m)}>{t("Market.Action.Uninstall")}</button>
            {/if}
          </div>
        {/if}
      </div>
    {:else}
      <p class="small muted">{t("Common.Loading")}</p>
    {/each}
  </div>
  {#if error}<p class="notice bad small">{error}</p>{/if}
</Modal>

<style>
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 14px;
    color: var(--muted, inherit);
  }
  .facts .warn {
    color: var(--warn);
  }
  .tabs {
    display: flex;
    gap: 4px;
    border-bottom: 1px solid var(--line);
  }
  .tab {
    border: 0;
    border-bottom: 2px solid transparent;
    background: transparent;
    padding: 6px 12px;
    font: inherit;
    color: inherit;
    cursor: pointer;
  }
  .tab.active {
    border-bottom-color: var(--accent);
    font-weight: 600;
  }
  .list {
    display: grid;
    gap: 8px;
  }
  .item {
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 10px 12px;
    display: grid;
    gap: 6px;
  }
  .item.current {
    border-color: var(--accent);
  }
  .head,
  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .item p {
    margin: 0;
  }
  .chip.accent {
    color: var(--accent);
    border-color: var(--accent);
  }
  .remedy {
    color: var(--warn);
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
