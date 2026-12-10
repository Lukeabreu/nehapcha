<script lang="ts">
  import * as api from "../lib/api";
  import { t, type Locale, type MessageKey } from "../lib/i18n";
  import { createPending } from "../lib/pending.svelte";
  import { detector, health, macroState, mobile, audioError } from "../lib/stores/runtime";

  let { locale }: { locale: Locale } = $props();
  const pending = createPending();

  const healthKey = (status: api.HealthStatus) => `health.${status}` as MessageKey;
  const macroKey = (state: api.MacroStateName) => `macro.state.${state}` as MessageKey;
  const channelKey = (channel: string) =>
    (({ ntfy: "channel.ntfy", "ntfy-channels": "channel.ntfyChannels", telegram: "channel.telegram", whatsapp: "channel.whatsapp" }) as Record<string, MessageKey>)[channel] ?? null;
</script>

<div class="stack">
  <section class="card" aria-labelledby="home-detector">
    <h2 id="home-detector">{t("home.detector", locale)}</h2>
    <dl class="status-list">
      <div>
        <dt>{t("status.monitoring", locale)}</dt>
        <dd>{t($detector?.running ? "status.active" : "status.inactive", locale)}</dd>
      </div>
      <div>
        <dt>{t("home.captcha", locale)}</dt>
        <dd>{t($detector?.captchaPresent ? "home.captchaPresent" : "home.captchaAbsent", locale)}</dd>
      </div>
    </dl>
    {#if $detector?.monitorFallback}<p class="hint" role="status">{t("home.monitorFallback", locale)}</p>{/if}
    {#if $detector?.lastError}<p class="error" role="status">{$detector.lastError}</p>{/if}
    <div class="row">
      {#if $detector?.running}
        <button class="btn" type="button" aria-busy={pending.busy.detector ?? false} disabled={pending.busy.detector}
          onclick={() => pending.run("detector", api.stopDetector)}>{t("home.stopDetector", locale)}</button>
      {:else}
        <button class="btn" type="button" aria-busy={pending.busy.detector ?? false} disabled={pending.busy.detector}
          onclick={() => pending.run("detector", api.startDetector)}>{t("home.startDetector", locale)}</button>
      {/if}
      {#if pending.errors.detector}<p class="error" role="alert">{pending.errors.detector}</p>{/if}
    </div>
  </section>

  <section class="card" aria-labelledby="home-macro">
    <h2 id="home-macro">{t("nav.macro", locale)}</h2>
    <p>{t(macroKey($macroState?.state ?? "unavailable"), locale)}</p>
    {#if $macroState?.hotkeyError}<p class="error">{$macroState.hotkeyError}</p>{/if}
  </section>

  <section class="card" aria-labelledby="home-mobile">
    <h2 id="home-mobile">{t("nav.mobile", locale)}</h2>
    {#if $mobile?.available}
      <dl class="status-list">
        <div><dt>{t("mobile.paired", locale)}</dt><dd>{$mobile.devices.length}</dd></div>
        <div><dt>{t("mobile.authenticated", locale)}</dt><dd>{$mobile.authenticated}</dd></div>
        <div><dt>{t("mobile.open", locale)}</dt><dd>{$mobile.webrtcOpen}</dd></div>
      </dl>
    {:else}
      <p class="error">{$mobile?.error ?? t("mobile.unavailable", locale)}</p>
    {/if}
  </section>

  <section class="card" aria-labelledby="home-channels">
    <h2 id="home-channels">{t("nav.notifications", locale)}</h2>
    <ul class="plain-list">
      {#each $health as entry (entry.channel)}
        {@const key = channelKey(entry.channel)}
        <li class="row">
          <strong>{key ? t(key, locale) : entry.channel}</strong>
          <span>{t(healthKey(entry.status), locale)}</span>
          {#if entry.message}<span class="hint">{entry.message}</span>{/if}
        </li>
      {/each}
    </ul>
    {#if $audioError}<p class="error">{t("settings.soundError", locale)}: {$audioError}</p>{/if}
  </section>
</div>
