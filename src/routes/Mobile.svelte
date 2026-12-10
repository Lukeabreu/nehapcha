<script lang="ts">
  import * as api from "../lib/api";
  import QrCode from "../lib/components/QrCode.svelte";
  import { t, type Locale } from "../lib/i18n";
  import { createPending } from "../lib/pending.svelte";
  import { mobile } from "../lib/stores/runtime";

  let { locale }: { locale: Locale } = $props();
  const pending = createPending();
  let offer = $state<api.PairingView | null>(null);

  async function pair() {
    const result = await pending.run("pair", api.createPairingOffer);
    if (result) offer = result;
  }

  const expiresAt = (seconds: number) => new Date(seconds * 1000).toLocaleTimeString(locale);
</script>

<div class="stack">
  {#if $mobile && !$mobile.available}
    <p class="error" role="alert">{$mobile.error ?? t("mobile.unavailable", locale)}</p>
  {/if}

  <section class="card" aria-labelledby="mobile-pairing">
    <h2 id="mobile-pairing">{t("mobile.pairing", locale)}</h2>
    <p class="hint">{t("mobile.pairingHint", locale)}</p>
    <div class="row">
      <button class="btn" type="button" aria-busy={pending.busy.pair ?? false} disabled={pending.busy.pair} onclick={pair}>
        {t(offer ? "mobile.newQr" : "mobile.showQr", locale)}
      </button>
      {#if pending.errors.pair}<p class="error" role="alert">{pending.errors.pair}</p>{/if}
    </div>
    {#if offer}
      <QrCode value={offer.payload} label={t("mobile.qrLabel", locale)} />
      <p class="hint">{t("mobile.expiresAt", locale)} {expiresAt(offer.expiresAt)} · <span class="mono">{offer.url}</span></p>
    {/if}
  </section>

  <section class="card" aria-labelledby="mobile-connection">
    <h2 id="mobile-connection">{t("mobile.connection", locale)}</h2>
    <dl class="status-list">
      <div><dt>{t("mobile.port", locale)}</dt><dd>{$mobile?.port ?? "—"}</dd></div>
      <div><dt>{t("mobile.authenticated", locale)}</dt><dd>{$mobile?.authenticated ?? 0}</dd></div>
      <div><dt>{t("mobile.open", locale)}</dt><dd>{$mobile?.webrtcOpen ?? 0}</dd></div>
      <div><dt>{t("mobile.lastError", locale)}</dt><dd>{$mobile?.lastWebrtcError ?? "—"}</dd></div>
    </dl>
    {#if $mobile?.error && $mobile.available}<p class="error">{$mobile.error}</p>{/if}
    <label class="check">
      <input type="checkbox" checked={$mobile?.interactive ?? false} disabled={!$mobile?.available || pending.busy.interactive}
        aria-busy={pending.busy.interactive ?? false}
        onchange={(event) => {
          const wanted = event.currentTarget.checked;
          event.currentTarget.checked = !wanted;
          pending.run("interactive", () => api.setInteractive(wanted));
        }} />
      {t("mobile.interactive", locale)}
    </label>
    <p class="hint">{t("mobile.interactiveHint", locale)}</p>
    {#if pending.errors.interactive}<p class="error" role="alert">{pending.errors.interactive}</p>{/if}
  </section>

  <section class="card" aria-labelledby="mobile-devices">
    <h2 id="mobile-devices">{t("mobile.devices", locale)}</h2>
    {#if !$mobile?.devices.length}<p class="hint">{t("mobile.noDevices", locale)}</p>{/if}
    <ul class="plain-list">
      {#each $mobile?.devices ?? [] as device (device.id)}
        <li class="row">
          <span class="mono">{device.id}</span>
          <span class="hint">{t(device.pushEnabled ? "mobile.pushOn" : "mobile.pushOff", locale)}</span>
          <button class="btn" type="button" aria-label={`${t("mobile.revoke", locale)} ${device.id}`}
            aria-busy={pending.busy[`revoke:${device.id}`] ?? false} disabled={pending.busy[`revoke:${device.id}`]}
            onclick={() => pending.run(`revoke:${device.id}`, () => api.revokeDevice(device.id))}>{t("mobile.revoke", locale)}</button>
          {#if pending.errors[`revoke:${device.id}`]}<p class="error" role="alert">{pending.errors[`revoke:${device.id}`]}</p>{/if}
        </li>
      {/each}
    </ul>
  </section>
</div>
