<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "../lib/api";
  import QrCode from "../lib/components/QrCode.svelte";
  import { t, type Locale, type MessageKey } from "../lib/i18n";
  import { createPending } from "../lib/pending.svelte";
  import { health, whatsappEvent } from "../lib/stores/runtime";

  let { locale }: { locale: Locale } = $props();
  const pending = createPending();

  let view = $state<api.NotificationsView | null>(null);
  let phoneServer = $state("");
  let channelName = $state("");
  let channelServer = $state("https://ntfy.sh");
  let subscribe = $state<{ id: string; url: string } | null>(null);
  let copied = $state<string | null>(null);
  let token = $state("");
  let chatId = $state("");
  let recipient = $state("");
  let pairPhone = $state("");

  function accept(next: api.NotificationsView | undefined) {
    if (!next) return;
    view = next;
    phoneServer = next.phonePush.server;
  }

  onMount(() => {
    pending.run("load", api.getNotifications).then(accept);
  });

  async function showLink(id: string) {
    const url = await pending.run(`link:${id}`, () => api.ntfySubscribeUrl(id));
    if (url) subscribe = { id, url };
  }

  async function copyLink(id: string) {
    const url = subscribe?.id === id ? subscribe.url : await pending.run(`link:${id}`, () => api.ntfySubscribeUrl(id));
    if (!url) return;
    await pending.run(`copy:${id}`, () => navigator.clipboard.writeText(url));
    if (!pending.errors[`copy:${id}`]) copied = id;
  }

  async function saveToken(event: SubmitEvent) {
    event.preventDefault();
    const next = await pending.run("token", () => api.setTelegramToken(token));
    if (next) {
      token = "";
      accept(next);
    }
  }

  const healthOf = (channel: api.ChannelName) => $health.find((entry) => entry.channel === channel);
  const healthKey = (status: api.HealthStatus) => `health.${status}` as MessageKey;
</script>

{#snippet channelHealth(channel: api.ChannelName)}
  {@const entry = healthOf(channel)}
  <div class="row">
    <span>{t("notifications.health", locale)}: <strong>{entry ? t(healthKey(entry.status), locale) : "—"}</strong></span>
    {#if entry?.message}<span class="hint">{entry.message}</span>{/if}
    {#if entry?.droppedAlerts}<span class="hint">{t("notifications.dropped", locale)}: {entry.droppedAlerts}</span>{/if}
    <button class="btn" type="button" aria-busy={pending.busy[`test:${channel}`] ?? false} disabled={pending.busy[`test:${channel}`]}
      onclick={() => pending.run(`test:${channel}`, () => api.testChannel(channel))}>{t("notifications.test", locale)}</button>
  </div>
  {#if pending.errors[`test:${channel}`]}<p class="error" role="alert">{pending.errors[`test:${channel}`]}</p>{/if}
{/snippet}

<div class="stack">
  {#if pending.errors.load}<p class="error" role="alert">{pending.errors.load}</p>{/if}

  {#if view}
    <section class="card" aria-labelledby="n-phones">
      <h2 id="n-phones">{t("notifications.phones", locale)}</h2>
      <p class="hint">{t("notifications.phonesHint", locale)} {view.phonePush.phonesWithAlerts}</p>
      <form class="row" onsubmit={(event) => {
        event.preventDefault();
        const enabled = (event.currentTarget.elements.namedItem("phone-enabled") as HTMLInputElement).checked;
        pending.run("phone", () => api.configurePhonePush(enabled, phoneServer)).then(accept);
      }}>
        <label class="check"><input name="phone-enabled" type="checkbox" checked={view.phonePush.enabled} />{t("notifications.enabled", locale)}</label>
        <label class="field"><span>{t("notifications.server", locale)}</span><input type="url" bind:value={phoneServer} /></label>
        <button class="btn" type="submit" aria-busy={pending.busy.phone ?? false} disabled={pending.busy.phone}>{t("action.save", locale)}</button>
      </form>
      {#if pending.errors.phone}<p class="error" role="alert">{pending.errors.phone}</p>{/if}
      {@render channelHealth("ntfy")}
    </section>

    <section class="card" aria-labelledby="n-channels">
      <h2 id="n-channels">{t("notifications.channels", locale)}</h2>
      <p class="hint">{t("notifications.channelsHint", locale)}</p>
      {#if view.channelsError}<p class="error">{view.channelsError}</p>{/if}
      <ul class="plain-list">
        {#each view.channels as channel (channel.id)}
          <li class="card">
            <div class="row">
              <strong>{channel.name}</strong>
              <span class="mono">{channel.server} · {channel.maskedTopic}</span>
              <label class="check">
                <input type="checkbox" checked={channel.enabled} disabled={pending.busy[`enable:${channel.id}`]}
                  aria-busy={pending.busy[`enable:${channel.id}`] ?? false}
                  onchange={(event) => {
                    const wanted = event.currentTarget.checked;
                    event.currentTarget.checked = !wanted;
                    pending.run(`enable:${channel.id}`, () => api.setNtfyChannelEnabled(channel.id, wanted)).then(accept);
                  }} />{t("notifications.enabled", locale)}
              </label>
            </div>
            <div class="row">
              <button class="btn" type="button" aria-busy={pending.busy[`link:${channel.id}`] ?? false}
                onclick={() => showLink(channel.id)}>{t("notifications.showQr", locale)}</button>
              <button class="btn" type="button" aria-busy={pending.busy[`copy:${channel.id}`] ?? false}
                onclick={() => copyLink(channel.id)}>{t("notifications.copyLink", locale)}</button>
              <button class="btn" type="button" aria-busy={pending.busy[`rotate:${channel.id}`] ?? false}
                disabled={pending.busy[`rotate:${channel.id}`]}
                onclick={() => pending.run(`rotate:${channel.id}`, () => api.rotateNtfyChannel(channel.id)).then((next) => {
                  if (next) subscribe = null;
                  accept(next);
                })}>{t("notifications.rotate", locale)}</button>
              <button class="btn" type="button" aria-busy={pending.busy[`remove:${channel.id}`] ?? false}
                disabled={pending.busy[`remove:${channel.id}`]}
                onclick={() => pending.run(`remove:${channel.id}`, () => api.removeNtfyChannel(channel.id)).then(accept)}>{t("action.remove", locale)}</button>
              {#if copied === channel.id}<span class="hint" role="status">{t("notifications.copied", locale)}</span>{/if}
            </div>
            {#each ["enable", "link", "copy", "rotate", "remove"] as key}
              {#if pending.errors[`${key}:${channel.id}`]}<p class="error" role="alert">{pending.errors[`${key}:${channel.id}`]}</p>{/if}
            {/each}
            {#if subscribe?.id === channel.id}
              <QrCode value={subscribe.url} label={t("notifications.qrLabel", locale)} />
              <p class="hint">{t("notifications.subscribeHint", locale)}</p>
            {/if}
          </li>
        {/each}
      </ul>
      <form class="row" onsubmit={(event) => {
        event.preventDefault();
        pending.run("create", () => api.createNtfyChannel(channelName, channelServer)).then((next) => {
          if (next) channelName = "";
          accept(next);
        });
      }}>
        <label class="field"><span>{t("notifications.channelName", locale)}</span><input type="text" maxlength="64" required bind:value={channelName} /></label>
        <label class="field"><span>{t("notifications.server", locale)}</span><input type="url" required bind:value={channelServer} /></label>
        <button class="btn" type="submit" aria-busy={pending.busy.create ?? false} disabled={pending.busy.create}>{t("notifications.createChannel", locale)}</button>
      </form>
      {#if pending.errors.create}<p class="error" role="alert">{pending.errors.create}</p>{/if}
      {@render channelHealth("ntfy-channels")}
    </section>

    <section class="card" aria-labelledby="n-telegram">
      <h2 id="n-telegram">{t("channel.telegram", locale)}</h2>
      <form class="row" onsubmit={saveToken}>
        <label class="field">
          <span>{t("notifications.botToken", locale)} — {t(view.telegram.tokenSaved ? "notifications.saved" : "notifications.notSaved", locale)}</span>
          <input type="password" autocomplete="off" spellcheck="false" bind:value={token} />
        </label>
        <button class="btn" type="submit" disabled={!token || pending.busy.token} aria-busy={pending.busy.token ?? false}>{t("action.save", locale)}</button>
        <button class="btn" type="button" disabled={!view.telegram.tokenSaved || pending.busy.clear} aria-busy={pending.busy.clear ?? false}
          onclick={() => pending.run("clear", api.clearTelegramToken).then(accept)}>{t("notifications.clearToken", locale)}</button>
        <button class="btn" type="button" disabled={!view.telegram.tokenSaved || pending.busy.verify} aria-busy={pending.busy.verify ?? false}
          onclick={() => pending.run("verify", api.verifyTelegram).then(accept)}>{t("notifications.verify", locale)}</button>
      </form>
      {#each ["token", "clear", "verify"] as key}
        {#if pending.errors[key]}<p class="error" role="alert">{pending.errors[key]}</p>{/if}
      {/each}
      <form class="row" onsubmit={(event) => {
        event.preventDefault();
        const enabled = (event.currentTarget.elements.namedItem("tg-enabled") as HTMLInputElement).checked;
        pending.run("telegram", () => api.configureTelegram(enabled, chatId.trim() ? chatId : null)).then((next) => {
          if (next) chatId = "";
          accept(next);
        });
      }}>
        <label class="check"><input name="tg-enabled" type="checkbox" checked={view.telegram.enabled} />{t("notifications.enabled", locale)}</label>
        <label class="field"><span>{t("notifications.chatId", locale)} {view.telegram.chatIdMasked ? `(${view.telegram.chatIdMasked})` : ""}</span>
          <input type="text" autocomplete="off" bind:value={chatId} /></label>
        <button class="btn" type="submit" aria-busy={pending.busy.telegram ?? false} disabled={pending.busy.telegram}>{t("action.save", locale)}</button>
      </form>
      {#if pending.errors.telegram}<p class="error" role="alert">{pending.errors.telegram}</p>{/if}
      {@render channelHealth("telegram")}
    </section>

    <section class="card" aria-labelledby="n-whatsapp">
      <h2 id="n-whatsapp">{t("channel.whatsapp", locale)}</h2>
      <p class="hint">{t("notifications.whatsappWarning", locale)}</p>
      {#if !view.whatsapp.available}<p class="error">{t("notifications.whatsappUnavailable", locale)}</p>{/if}
      <form class="row" onsubmit={(event) => {
        event.preventDefault();
        const enabled = (event.currentTarget.elements.namedItem("wa-enabled") as HTMLInputElement).checked;
        pending.run("whatsapp", () => api.configureWhatsApp(enabled, recipient.trim() ? recipient : null)).then((next) => {
          if (next) recipient = "";
          accept(next);
        });
      }}>
        <label class="check"><input name="wa-enabled" type="checkbox" checked={view.whatsapp.enabled} />{t("notifications.enabled", locale)}</label>
        <label class="field"><span>{t("notifications.recipient", locale)} {view.whatsapp.recipientMasked ? `(${view.whatsapp.recipientMasked})` : ""}</span>
          <input type="text" inputmode="tel" autocomplete="off" bind:value={recipient} /></label>
        <button class="btn" type="submit" aria-busy={pending.busy.whatsapp ?? false} disabled={pending.busy.whatsapp}>{t("action.save", locale)}</button>
      </form>
      {#if pending.errors.whatsapp}<p class="error" role="alert">{pending.errors.whatsapp}</p>{/if}
      <div class="row">
        <button class="btn" type="button" aria-busy={pending.busy.pairQr ?? false} disabled={pending.busy.pairQr}
          onclick={() => pending.run("pairQr", api.whatsappPairQr)}>{t("notifications.pairQr", locale)}</button>
        <label class="field"><span>{t("notifications.pairPhone", locale)}</span><input type="text" inputmode="tel" autocomplete="off" bind:value={pairPhone} /></label>
        <button class="btn" type="button" aria-busy={pending.busy.pairCode ?? false} disabled={!pairPhone || pending.busy.pairCode}
          onclick={() => pending.run("pairCode", () => api.whatsappPairCode(pairPhone))}>{t("notifications.pairCode", locale)}</button>
        <button class="btn" type="button" aria-busy={pending.busy.logout ?? false} disabled={pending.busy.logout}
          onclick={() => pending.run("logout", api.whatsappLogout).then(accept)}>{t("notifications.logout", locale)}</button>
      </div>
      {#each ["pairQr", "pairCode", "logout"] as key}
        {#if pending.errors[key]}<p class="error" role="alert">{pending.errors[key]}</p>{/if}
      {/each}
      {#if $whatsappEvent?.kind === "qr"}
        <QrCode value={$whatsappEvent.qr} label={t("notifications.whatsappQr", locale)} />
      {:else if $whatsappEvent?.kind === "pairingCode"}
        <p>{t("notifications.pairingCodeIs", locale)} <strong class="mono">{$whatsappEvent.code}</strong></p>
      {:else if $whatsappEvent?.kind === "ready"}
        <p role="status">{t("notifications.whatsappReady", locale)} {$whatsappEvent.meMasked}</p>
      {:else if $whatsappEvent?.kind === "loggedOut"}
        <p role="status">{t("notifications.whatsappLoggedOut", locale)}</p>
      {:else if $whatsappEvent?.kind === "failed"}
        <p class="error" role="status">{t("notifications.whatsappFailed", locale)} ({$whatsappEvent.code})</p>
      {/if}
      {@render channelHealth("whatsapp")}
    </section>
  {/if}
</div>
