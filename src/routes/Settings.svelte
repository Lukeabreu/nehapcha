<script lang="ts">
  import * as api from "../lib/api";
  import { t, type Locale } from "../lib/i18n";
  import { createPending } from "../lib/pending.svelte";
  import { audioError } from "../lib/stores/runtime";
  import { updater } from "../lib/updater.svelte";
  import { onMount, tick } from "svelte";

  let {
    locale,
    settings,
    version = null,
    warnings = [],
    onSaved
  }: {
    locale: Locale;
    settings: api.SettingsView;
    version?: string | null;
    warnings?: string[];
    onSaved: (settings: api.SettingsView) => void;
  } = $props();

  const pending = createPending();
  // The form edits a copy; the app only changes when Rust returns the saved settings.
  const copyOfSaved = () => structuredClone($state.snapshot(settings));
  let draft = $state<api.SettingsView>(copyOfSaved());
  $effect(() => {
    draft = copyOfSaved();
  });

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const saved = await pending.run("save", () => api.updateSettings($state.snapshot(draft)));
    if (saved) onSaved(saved);
  }

  let monitors = $state<api.MonitorInfo[] | null>(null);
  let input = $state<api.InputView | null>(null);
  onMount(() => {
    void pending.run("monitors", api.listMonitors).then((listed) => (monitors = listed ?? null));
    void pending.run("inputLoad", api.getInput).then((view) => (input = view ?? null));
  });

  async function changeInput(select: HTMLSelectElement, backend: api.InputBackendKind) {
    const view = await pending.run("input", () => api.setInputBackend(backend));
    if (view) input = view;
    // A refused change leaves the select on what Rust still uses.
    if (input) select.value = input.backend;
  }
  const savedMonitorMissing = $derived(
    !!settings.capture.monitor && !!monitors && !monitors.some((monitor) => monitor.name === settings.capture.monitor)
  );
  const monitorLabel = (monitor: api.MonitorInfo) =>
    `${monitor.label} — ${monitor.width}×${monitor.height}` +
    (monitor.primary ? ` (${t("settings.monitorIsPrimary", locale)})` : "");

  let confirmingUpdate = $state(false);
  let confirmText = $state<HTMLElement>();
  let installButton = $state<HTMLButtonElement>();

  async function askToInstall() {
    confirmingUpdate = true;
    await tick();
    confirmText?.focus();
  }

  async function cancelInstall() {
    confirmingUpdate = false;
    await tick();
    installButton?.focus();
  }

  function installUpdate() {
    confirmingUpdate = false;
    void updater.install();
  }

  const updateStatus = $derived.by(() => {
    switch (updater.phase) {
      case "checking":
        return t("updates.checking", locale);
      case "upToDate":
        return t("updates.upToDate", locale);
      case "available":
        return updater.update ? `${t("updates.available", locale)}: ${updater.update.version}` : "";
      case "installing":
        if (updater.downloaded) return t("updates.installing", locale);
        return updater.percent === null
          ? `${t("updates.downloading", locale)}…`
          : `${t("updates.downloading", locale)}: ${updater.percent}%`;
      default:
        return "";
    }
  });

  async function changeLocale(next: Locale) {
    const saved = await pending.run("locale", () => api.updateSettings({ ...$state.snapshot(settings), locale: next }));
    if (saved) onSaved(saved);
  }
</script>

<div class="stack">
  <section class="card" aria-labelledby="settings-language">
    <h2 id="settings-language">{t("settings.language", locale)}</h2>
    <label class="field">
      <span>{t("settings.language", locale)}</span>
      <select value={settings.locale} aria-busy={pending.busy.locale ?? false} disabled={pending.busy.locale}
        onchange={(event) => changeLocale(event.currentTarget.value as Locale)}>
        <option value="pt-BR">Português (Brasil)</option>
        <option value="en">English</option>
      </select>
    </label>
    {#if pending.errors.locale}<p class="error" role="alert">{pending.errors.locale}</p>{/if}
  </section>

  <section class="card" aria-labelledby="settings-updates">
    <h2 id="settings-updates">{t("updates.title", locale)}</h2>
    <dl class="status-list">
      <div>
        <dt>{t("updates.currentVersion", locale)}</dt>
        <dd>{version ?? "—"}</dd>
      </div>
      {#if updater.update}
        <div>
          <dt>{t("updates.newVersion", locale)}</dt>
          <dd>{updater.update.version}</dd>
        </div>
      {/if}
    </dl>
    <p class="hint" role="status">{updateStatus}</p>
    {#if updater.phase === "installing" && !updater.downloaded}
      <progress max="100" value={updater.percent ?? undefined} aria-label={t("updates.downloading", locale)}></progress>
    {/if}
    {#if updater.update?.body}
      <details>
        <summary>{t("updates.notes", locale)}</summary>
        <p class="notes">{updater.update.body}</p>
      </details>
    {/if}
    <div class="row">
      <button class="btn" type="button" aria-busy={updater.phase === "checking"}
        disabled={updater.phase === "checking" || updater.phase === "installing"}
        onclick={() => updater.check()}>{t("updates.check", locale)}</button>
      {#if updater.update && !confirmingUpdate}
        <button class="btn" type="button" bind:this={installButton} aria-busy={updater.phase === "installing"}
          disabled={updater.phase !== "available"} onclick={askToInstall}>{t("updates.install", locale)}</button>
      {/if}
    </div>
    {#if updater.checkError}
      {#if updater.checkWasAutomatic}
        <p class="error">{t("updates.autoCheckError", locale)}: {updater.checkError}</p>
      {:else}
        <p class="error" role="alert">{t("updates.checkError", locale)}: {updater.checkError}</p>
      {/if}
    {/if}
    {#if confirmingUpdate && updater.update}
      <div class="confirm" role="group" aria-labelledby="update-confirm-text">
        <p id="update-confirm-text" tabindex="-1" bind:this={confirmText}>
          {t("updates.confirm", locale)} ({updater.update.version})
        </p>
        <div class="row">
          <button class="btn" type="button" onclick={installUpdate}>{t("updates.confirmInstall", locale)}</button>
          <button class="btn" type="button" onclick={cancelInstall}>{t("updates.cancel", locale)}</button>
        </div>
      </div>
    {/if}
    {#if updater.installError}
      <p class="error" role="alert">{t("updates.installError", locale)}: {updater.installError}</p>
    {/if}
  </section>

  <form class="stack" onsubmit={save}>
    <section class="card" aria-labelledby="settings-sound">
      <h2 id="settings-sound">{t("settings.sound", locale)}</h2>
      <label class="check"><input type="checkbox" bind:checked={draft.sound.enabled} />{t("settings.soundEnabled", locale)}</label>
      <label class="field">
        <span>{t("settings.volume", locale)}: {draft.sound.volume}</span>
        <input type="range" min="0" max="100" step="1" bind:value={draft.sound.volume} />
      </label>
      <label class="field">
        <span>{t("settings.repeat", locale)}</span>
        <input type="number" min="0" max="3600" bind:value={draft.sound.repeatSeconds} />
      </label>
      <div class="row">
        <button class="btn" type="button" aria-busy={pending.busy.test ?? false} disabled={pending.busy.test}
          onclick={() => pending.run("test", api.testSound)}>{t("settings.testSound", locale)}</button>
        <button class="btn" type="button" aria-busy={pending.busy.stop ?? false} disabled={pending.busy.stop}
          onclick={() => pending.run("stop", api.stopSound)}>{t("settings.stopSound", locale)}</button>
      </div>
      {#if pending.errors.test}<p class="error" role="alert">{pending.errors.test}</p>{/if}
      {#if pending.errors.stop}<p class="error" role="alert">{pending.errors.stop}</p>{/if}
      {#if $audioError}<p class="error">{t("settings.soundError", locale)}: {$audioError}</p>{/if}
    </section>

    <section class="card" aria-labelledby="settings-capture">
      <h2 id="settings-capture">{t("settings.capture", locale)}</h2>
      <label class="field">
        <span>{t("settings.captureMode", locale)}</span>
        <select bind:value={draft.capture.mode}>
          <option value="screen">{t("settings.captureScreen", locale)}</option>
          <option value="window">{t("settings.captureWindow", locale)}</option>
        </select>
      </label>
      <label class="field">
        <span>{t("settings.monitor", locale)}</span>
        <select bind:value={draft.capture.monitor} disabled={!monitors}
          aria-describedby={pending.errors.monitors ? "settings-monitor-error" : undefined}>
          <option value={null}>{t("settings.monitorPrimary", locale)}</option>
          {#each monitors ?? [] as monitor (monitor.name)}
            <option value={monitor.name}>{monitorLabel(monitor)}</option>
          {/each}
          {#if savedMonitorMissing && settings.capture.monitor}
            <option value={settings.capture.monitor}>{settings.capture.monitor} ({t("settings.monitorMissing", locale)})</option>
          {/if}
        </select>
      </label>
      {#if pending.errors.monitors}
        <p class="error" id="settings-monitor-error">{t("settings.monitorUnavailable", locale)}: {pending.errors.monitors}</p>
      {/if}
      <label class="field">
        <span>{t("settings.windowTitle", locale)}</span>
        <input type="text" maxlength="256" bind:value={draft.capture.windowTitle} />
      </label>
      <label class="field">
        <span>{t("settings.interval", locale)}</span>
        <input type="number" min="50" max="10000" step="50" bind:value={draft.capture.intervalMs} />
      </label>
      <label class="field">
        <span>{t("settings.streamFps", locale)}</span>
        <input type="number" min="0" max="30" bind:value={draft.streamFps} />
      </label>
    </section>

    <div class="row">
      <button class="btn" type="submit" aria-busy={pending.busy.save ?? false} disabled={pending.busy.save}>{t("action.save", locale)}</button>
      {#if pending.errors.save}<p class="error" role="alert">{pending.errors.save}</p>{/if}
    </div>
  </form>

  <section class="card" aria-labelledby="settings-input">
    <h2 id="settings-input">{t("settings.input", locale)}</h2>
    {#if input}
      <label class="field">
        <span>{t("settings.inputBackend", locale)}</span>
        <select value={input.backend} aria-busy={pending.busy.input ?? false}
          disabled={!input.supported || pending.busy.input}
          onchange={(event) => changeInput(event.currentTarget, event.currentTarget.value as api.InputBackendKind)}>
          <option value="sendinput">{t("settings.inputSendInput", locale)}</option>
          <option value="viiper">{t("settings.inputViiper", locale)}</option>
        </select>
      </label>
      {#if input.supported}
        <p class="hint">{t("settings.inputHint", locale)}</p>
      {:else}
        <p class="hint">{t("settings.inputUnsupported", locale)}</p>
      {/if}
      {#if input.error}
        <p class="error">{t("settings.inputError", locale)}: {input.error}</p>
        {#if input.backend === "viiper" && input.supported}
          <div class="row">
            <button class="btn" type="button" aria-busy={pending.busy.input ?? false} disabled={pending.busy.input}
              onclick={() => pending.run("input", () => api.setInputBackend("viiper")).then((view) => {
                if (view) input = view;
              })}>{t("settings.inputRetry", locale)}</button>
          </div>
        {/if}
      {/if}
      {#if pending.errors.input}<p class="error" role="alert">{pending.errors.input}</p>{/if}
    {:else if pending.errors.inputLoad}
      <p class="error">{t("settings.inputLoadError", locale)}: {pending.errors.inputLoad}</p>
    {/if}
  </section>

  {#if warnings.length}
    <section class="card" aria-labelledby="settings-warnings">
      <h2 id="settings-warnings">{t("settings.warnings", locale)}</h2>
      <ul class="plain-list">{#each warnings as warning}<li class="hint">{warning}</li>{/each}</ul>
    </section>
  {/if}
</div>

<style>
  .confirm {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .confirm p {
    margin: 0;
  }

  .notes {
    margin: var(--space-2) 0 0;
    white-space: pre-wrap;
  }

  progress {
    width: 100%;
    max-width: 320px;
  }
</style>
