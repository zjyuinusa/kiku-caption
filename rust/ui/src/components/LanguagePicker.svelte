<script lang="ts">
  // 「自动（API）」 and the languages an installed model serves. Only the user's own pick calls
  // `onchange`; a language without a model shows 「请选择」.
  import { tick } from "svelte";
  import { langName, t } from "../i18n.svelte";
  import { API_CHOICE, modelName, models } from "../models.svelte";

  let {
    label,
    value,
    disabled = false,
    inline = false,
    onchange,
  }: {
    label: string;
    /** The wanted choice: API_CHOICE or a language code. */
    value: string;
    disabled?: boolean;
    inline?: boolean;
    onchange: (value: string) => void | Promise<void>;
  } = $props();

  const shown = $derived(models.usable(value));
  const active = $derived(shown && shown !== API_CHOICE ? models.activeModel(shown) : undefined);
  const tip = $derived(active ? `${t("Picker.Tip")}\n${t("Picker.Uses", modelName(active))}` : t("Picker.Tip"));

  async function pick(e: Event & { currentTarget: HTMLSelectElement }) {
    const select = e.currentTarget;
    const next = select.value;
    if (next) await onchange(next);
    await tick();
    // Back to what is really chosen when saving failed.
    select.value = models.usable(value);
  }
</script>

<div class="picker" class:inline>
  <label class="field" class:inline>
    <span>{label}</span>
    <select value={shown} disabled={disabled || !models.loaded} title={tip} onchange={pick}>
      {#if !shown}<option value="" disabled>{models.loaded ? t("Picker.Choose") : t("Common.Loading")}</option>{/if}
      <option value={API_CHOICE}>{t("Picker.Auto")}</option>
      {#each models.availableCodes as code (code)}
        <option value={code}>{langName(code)}</option>
      {/each}
    </select>
  </label>
  {#if models.loaded && !disabled}
    {#if !shown}
      <div class="hint">
        <span class="chip">{t("Picker.Missing")}</span>
        <button class="link" onclick={() => models.open(models.filterFor(value))}>{t("Picker.OpenMarket")}</button>
      </div>
    {:else if shown === API_CHOICE && !models.asrReady}
      <div class="hint">
        <button class="chip warn" onclick={() => (models.openApiSettings = true)}>{t("Home.NotConfiguredConfigure")}</button>
      </div>
    {/if}
  {/if}
</div>

<style>
  .picker {
    display: flex;
    align-items: end;
    gap: 8px;
    flex-wrap: wrap;
  }
  .picker.inline {
    align-items: center;
  }
  .field.inline {
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: 6px;
  }
  .hint {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    min-height: 35px;
  }
  button.chip {
    font-size: 12px;
    padding: 1px 8px;
    border-radius: 999px;
    background: var(--warn-soft);
    border-color: #efd9b0;
  }
  .link {
    border: 0;
    background: transparent;
    padding: 2px 0;
    font-size: 12px;
    color: var(--accent);
    text-decoration: underline;
  }
  .link:hover:not(:disabled) {
    background: transparent;
  }
</style>
