<script lang="ts">
  import { invoke, isTauri } from "@tauri-apps/api/core";
  import { onMount } from "svelte";
  import * as api from "./lib/api";
  import AppShell, { type Route, type RuntimeInfo } from "./lib/components/AppShell.svelte";
  import { resolveLocale, t, type Locale } from "./lib/i18n";
  import { applySnapshot, connectRuntime, detector } from "./lib/stores/runtime";
  import { updater } from "./lib/updater.svelte";
  import Home from "./routes/Home.svelte";
  import Macro from "./routes/Macro.svelte";
  import Mobile from "./routes/Mobile.svelte";
  import Notifications from "./routes/Notifications.svelte";
  import Settings from "./routes/Settings.svelte";

  let route = $state<Route>("home");
  let locale = $state<Locale>(resolveLocale(typeof navigator !== "undefined" ? navigator.language : null));
  let runtime = $state<RuntimeInfo | null>(null);
  let settings = $state<api.SettingsView | null>(null);
  let warnings = $state<string[]>([]);
  let loadError = $state<string | null>(null);

  onMount(() => {
    if (!isTauri()) return;
    // A dev build has no release behind it; the button in Settings still checks on demand.
    if (!import.meta.env.DEV) void updater.check(true);

    let cancelled = false;
    let disconnect: (() => void) | undefined;
    invoke<RuntimeInfo>("get_runtime_status")
      .then((status) => {
        if (!cancelled) runtime = status;
      })
      .catch(() => {
        if (!cancelled) runtime = null;
      });
    // Listen before the snapshot so no event between the two is lost.
    connectRuntime()
      .then((stop) => {
        disconnect = stop;
        if (cancelled) stop();
        return api.getSnapshot();
      })
      .then((snapshot) => {
        if (cancelled) return;
        applySnapshot(snapshot);
        settings = snapshot.settings;
        warnings = snapshot.configWarnings;
        locale = snapshot.settings.locale;
      })
      .catch((error) => {
        if (!cancelled) loadError = api.errorText(error);
      });

    return () => {
      cancelled = true;
      disconnect?.();
    };
  });

  function onSettingsSaved(saved: api.SettingsView) {
    settings = saved;
    locale = saved.locale;
  }

  $effect(() => {
    document.documentElement.lang = locale;
  });
</script>

<AppShell {route} {locale} {runtime} monitoring={$detector?.running ?? false} onNavigate={(next) => (route = next)}>
  {@const updateNotice = route !== "settings" && updater.phase === "available" && updater.update}
  <div class="update-notice" class:visible={updateNotice}>
    <p role="status">
      {#if updateNotice && updater.update}{t("updates.notice", locale)} {updater.update.version}{/if}
    </p>
    {#if updateNotice}
      <button class="btn" type="button" onclick={() => (route = "settings")}>{t("updates.open", locale)}</button>
    {/if}
  </div>
  {#if loadError}
    <p class="error" role="alert">{t("app.loadError", locale)}: {loadError}</p>
  {:else if route === "home"}
    <Home {locale} />
  {:else if route === "macro"}
    <Macro {locale} />
  {:else if route === "mobile"}
    <Mobile {locale} />
  {:else if route === "notifications"}
    <Notifications {locale} />
  {:else if settings}
    <Settings {locale} {settings} {warnings} version={runtime?.version ?? null} onSaved={onSettingsSaved} />
  {/if}
</AppShell>

<style>
  .update-notice p {
    margin: 0;
  }

  .update-notice.visible {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
    margin: var(--space-4) 0;
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
  }
</style>
