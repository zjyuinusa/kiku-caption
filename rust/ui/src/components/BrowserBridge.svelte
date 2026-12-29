<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { api, errorText, type BridgeView } from "../api";
  import { t } from "../i18n.svelte";

  let view = $state<BridgeView | null>(null);
  let enabled = $state(false);
  let port = $state(47631);
  let ids = $state("");
  let saving = $state(false);
  let copied = $state(false);
  let status = $state<{ text: string; bad: boolean } | null>(null);
  let timer: ReturnType<typeof setInterval> | undefined;

  function adopt(v: BridgeView, form: boolean) {
    view = v;
    if (form) {
      enabled = v.enabled;
      port = v.port;
      ids = v.extensionIds.join("\n");
    }
  }

  async function refresh(form = false) {
    try {
      adopt(await api.bridgeStatus(), form);
    } catch (e) {
      status = { text: errorText(e), bad: true };
    }
  }

  onMount(() => {
    void refresh(true);
    // Connected clients and the audio session change on their own.
    timer = setInterval(() => void refresh(false), 2000);
  });
  onDestroy(() => clearInterval(timer));

  async function save() {
    saving = true;
    status = null;
    try {
      const v = await api.bridgeConfigure(enabled, Number(port), ids);
      adopt(v, true);
      status = v.error ? { text: v.error, bad: true } : { text: t("Settings.Saved"), bad: false };
    } catch (e) {
      status = { text: `${t("Settings.SaveFailed")} ${errorText(e)}`, bad: true };
    } finally {
      saving = false;
    }
  }

  async function regenerate() {
    if (!confirm(t("Bridge.RegenerateConfirm"))) return;
    try {
      adopt(await api.bridgeRegenerateToken(), false);
    } catch (e) {
      status = { text: errorText(e), bad: true };
    }
  }

  async function copy() {
    if (!view?.token) return;
    try {
      await navigator.clipboard.writeText(view.token);
      copied = true;
      setTimeout(() => (copied = false), 1500);
    } catch (e) {
      status = { text: errorText(e), bad: true };
    }
  }
</script>

<section class="card form">
  <p class="small muted">{t("Bridge.Intro")}</p>
  <label class="check"><input type="checkbox" bind:checked={enabled} /> {t("Bridge.Enable")}</label>
  <div class="small" class:bad={!!view?.error}>
    {#if view?.error}
      {view.error}
    {:else if view?.running}
      {t("Bridge.Status.Running", view.port, view.clients)}{view.audioActive ? ` · ${t("Bridge.Status.Audio")}` : ""}
    {:else}
      {t("Bridge.Status.Off")}
    {/if}
  </div>
  <label class="field">
    <span>{t("Bridge.Port")}</span>
    <input type="number" min="1024" max="65535" bind:value={port} />
  </label>
  <div class="field">
    <span>{t("Bridge.Token")}</span>
    <div class="row">
      <input class="token" readonly value={view?.token ?? ""} />
      <button type="button" onclick={copy} disabled={!view?.token}>{copied ? t("Bridge.Copied") : t("Bridge.Copy")}</button>
      <button type="button" onclick={regenerate}>{t("Bridge.Regenerate")}</button>
    </div>
    <span class="small muted">{t("Bridge.TokenHint")}</span>
  </div>
  <label class="field">
    <span>{t("Bridge.ExtensionIds")}</span>
    <textarea rows="3" spellcheck="false" bind:value={ids}></textarea>
    <span class="small muted">{t("Bridge.ExtensionIdsHint", view?.defaultExtensionId ?? "")}</span>
  </label>
  <p class="small muted">{t("Bridge.Privacy")}</p>
  <div class="row">
    {#if status}<span class="small {status.bad ? 'bad' : 'muted'}">{status.text}</span>{/if}
    <span class="spacer"></span>
    <button class="primary" disabled={saving} onclick={save}>{saving ? t("Settings.Saving") : t("Settings.Save")}</button>
  </div>
</section>

<style>
  .form {
    padding: 16px 18px;
    display: grid;
    gap: 14px;
    max-width: 760px;
  }
  .token {
    font-family: Consolas, monospace;
    width: 16rem;
    letter-spacing: 0.04em;
  }
  textarea {
    font-family: Consolas, monospace;
  }
  .bad {
    color: var(--danger);
  }
</style>
