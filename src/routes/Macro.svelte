<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "../lib/api";
  import { t, type Locale, type MessageKey } from "../lib/i18n";
  import { createPending } from "../lib/pending.svelte";
  import { macroState } from "../lib/stores/runtime";

  let { locale }: { locale: Locale } = $props();
  const pending = createPending();

  let saved = $state<api.MacroDefinition | null>(null);
  let draft = $state<api.MacroDefinition>({ hotkey: "F10", actions: [], repeat: "Once", targetWindow: null });
  let capturing = $state(false);

  onMount(async () => {
    const snapshot = await pending.run("load", api.getMacro);
    if (snapshot) {
      saved = snapshot.definition;
      draft = structuredClone(snapshot.definition);
    }
  });

  let current = $derived($macroState?.state ?? "unavailable");

  /** Maps a browser key to the hotkey names the core accepts (F1–F24, letters, digits, …). */
  function hotkeyFromEvent(event: KeyboardEvent): string | null {
    const named: Record<string, string> = {
      " ": "Space", Enter: "Enter", Tab: "Tab", Escape: "Escape", Backspace: "Backspace", Delete: "Delete",
      Insert: "Insert", Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown", ArrowUp: "Up",
      ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right", Pause: "Pause", PrintScreen: "PrintScreen"
    };
    if (/^F([1-9]|1\d|2[0-4])$/.test(event.key)) return event.key;
    if (/^Numpad\d$/.test(event.code)) return event.code;
    if (/^[a-z0-9]$/i.test(event.key)) return event.key.toUpperCase();
    return named[event.key] ?? null;
  }

  function onHotkeyKey(event: KeyboardEvent) {
    if (!capturing) return;
    if (event.key === "Tab" && !event.ctrlKey) return;
    event.preventDefault();
    const hotkey = hotkeyFromEvent(event);
    if (hotkey) {
      draft.hotkey = hotkey;
      capturing = false;
    }
  }

  const kindOf = (action: api.MacroAction) => Object.keys(action)[0] as "key" | "mouseButton" | "mouseMove" | "delay";

  function add(kind: "keyTap" | "click" | "mouseMove" | "delay") {
    if (kind === "keyTap") {
      draft.actions.push({ key: { key: "A", pressed: true } }, { key: { key: "A", pressed: false } });
    } else if (kind === "click") {
      draft.actions.push({ mouseButton: { button: "Left", pressed: true } }, { mouseButton: { button: "Left", pressed: false } });
    } else if (kind === "mouseMove") {
      draft.actions.push({ mouseMove: { x: 0, y: 0, relative: true } });
    } else {
      draft.actions.push({ delay: { duration_ms: 500 } });
    }
  }

  function move(index: number, by: number) {
    const target = index + by;
    if (target < 0 || target >= draft.actions.length) return;
    const [item] = draft.actions.splice(index, 1);
    draft.actions.splice(target, 0, item);
  }

  let repeatError = $state<string | null>(null);

  async function save() {
    const definition = $state.snapshot(draft);
    const hasDelay = definition.actions.some((action) => "delay" in action && action.delay.duration_ms > 0);
    repeatError = definition.repeat === "Loop" && !hasDelay ? t("macro.loopNeedsDelay", locale) : null;
    if (repeatError) return;
    definition.targetWindow = definition.targetWindow?.trim() || null;
    const snapshot = await pending.run("save", () => api.saveMacro(definition));
    if (snapshot) {
      saved = snapshot.definition;
      draft = structuredClone(snapshot.definition);
    }
  }

  const stateKey = (value: api.MacroStateName) => `macro.state.${value}` as MessageKey;
</script>

<div class="stack">
  <section class="card" aria-labelledby="macro-state">
    <h2 id="macro-state">{t("macro.stateTitle", locale)}</h2>
    <p role="status">{t(stateKey(current), locale)}</p>
    {#if $macroState?.hotkeyError}<p class="error">{t("macro.hotkeyError", locale)}: {$macroState.hotkeyError}</p>{/if}
    <div class="row">
      <button class="btn" type="button" disabled={current !== "stopped" || pending.busy.start}
        aria-busy={pending.busy.start ?? false} onclick={() => pending.run("start", api.startMacro)}>{t("macro.start", locale)}</button>
      <button class="btn" type="button" disabled={current !== "running" || pending.busy.pause}
        aria-busy={pending.busy.pause ?? false} onclick={() => pending.run("pause", api.pauseMacro)}>{t("macro.pause", locale)}</button>
      <button class="btn" type="button" disabled={current !== "paused" || pending.busy.resume}
        aria-busy={pending.busy.resume ?? false} onclick={() => pending.run("resume", api.resumeMacro)}>{t("macro.resume", locale)}</button>
      <button class="btn" type="button" disabled={current === "stopped" || current === "unavailable" || pending.busy.stop}
        aria-busy={pending.busy.stop ?? false} onclick={() => pending.run("stop", api.stopMacro)}>{t("macro.stop", locale)}</button>
    </div>
    {#each ["start", "pause", "resume", "stop"] as key}
      {#if pending.errors[key]}<p class="error" role="alert">{pending.errors[key]}</p>{/if}
    {/each}
  </section>

  <section class="card" aria-labelledby="macro-definition">
    <h2 id="macro-definition">{t("macro.definition", locale)}</h2>
    {#if pending.errors.load}<p class="error" role="alert">{pending.errors.load}</p>{/if}
    <div class="row">
      <label class="field">
        <span>{t("macro.hotkey", locale)}</span>
        <input type="text" readonly value={capturing ? t("macro.pressKey", locale) : draft.hotkey} onkeydown={onHotkeyKey} />
      </label>
      <button class="btn" type="button" aria-pressed={capturing} onclick={() => (capturing = !capturing)}>{t("macro.recordHotkey", locale)}</button>
      <label class="field">
        <span>{t("macro.repeat", locale)}</span>
        <select bind:value={draft.repeat} aria-invalid={repeatError ? true : undefined}
          aria-describedby={repeatError ? "macro-repeat-error" : undefined}>
          <option value="Once">{t("macro.repeatOnce", locale)}</option>
          <option value="Loop">{t("macro.repeatLoop", locale)}</option>
        </select>
      </label>
      {#if repeatError}<p class="error" id="macro-repeat-error" role="alert">{repeatError}</p>{/if}
      <label class="field">
        <span>{t("macro.targetWindow", locale)}</span>
        <input type="text" maxlength="256" value={draft.targetWindow ?? ""}
          oninput={(event) => (draft.targetWindow = event.currentTarget.value)} />
      </label>
    </div>

    <h3>{t("macro.actions", locale)}</h3>
    {#if draft.actions.length === 0}<p class="hint">{t("macro.noActions", locale)}</p>{/if}
    <ol class="plain-list">
      {#each draft.actions as action, index (index)}
        {@const kind = kindOf(action)}
        <li class="row">
          <span class="hint">{index + 1}.</span>
          {#if "key" in action}
            <label class="field"><span>{t("macro.key", locale)}</span>
              <select bind:value={action.key.key}>{#each api.KEYS as key}<option value={key}>{key}</option>{/each}</select></label>
            <label class="field"><span>{t("macro.keyEdge", locale)}</span>
              <select bind:value={action.key.pressed}><option value={true}>{t("macro.press", locale)}</option><option value={false}>{t("macro.release", locale)}</option></select></label>
          {:else if "mouseButton" in action}
            <label class="field"><span>{t("macro.button", locale)}</span>
              <select bind:value={action.mouseButton.button}>{#each api.MOUSE_BUTTONS as button}<option value={button}>{button}</option>{/each}</select></label>
            <label class="field"><span>{t("macro.keyEdge", locale)}</span>
              <select bind:value={action.mouseButton.pressed}><option value={true}>{t("macro.press", locale)}</option><option value={false}>{t("macro.release", locale)}</option></select></label>
          {:else if "mouseMove" in action}
            <label class="field"><span>X</span><input type="number" bind:value={action.mouseMove.x} /></label>
            <label class="field"><span>Y</span><input type="number" bind:value={action.mouseMove.y} /></label>
            <label class="check"><input type="checkbox" bind:checked={action.mouseMove.relative} />{t("macro.relative", locale)}</label>
          {:else}
            <label class="field"><span>{t("macro.delayMs", locale)}</span>
              <input type="number" min="0" max="3600000" bind:value={action.delay.duration_ms} /></label>
          {/if}
          <button class="btn" type="button" aria-label={`${t("macro.moveUp", locale)} ${index + 1}`} onclick={() => move(index, -1)}>↑</button>
          <button class="btn" type="button" aria-label={`${t("macro.moveDown", locale)} ${index + 1}`} onclick={() => move(index, 1)}>↓</button>
          <button class="btn" type="button" aria-label={`${t("action.remove", locale)} ${index + 1}`} data-kind={kind}
            onclick={() => draft.actions.splice(index, 1)}>{t("action.remove", locale)}</button>
        </li>
      {/each}
    </ol>
    <div class="row">
      <button class="btn" type="button" onclick={() => add("keyTap")}>{t("macro.addKey", locale)}</button>
      <button class="btn" type="button" onclick={() => add("click")}>{t("macro.addClick", locale)}</button>
      <button class="btn" type="button" onclick={() => add("mouseMove")}>{t("macro.addMove", locale)}</button>
      <button class="btn" type="button" onclick={() => add("delay")}>{t("macro.addDelay", locale)}</button>
    </div>
    <div class="row">
      <button class="btn" type="button" aria-busy={pending.busy.save ?? false} disabled={pending.busy.save} onclick={save}>{t("action.save", locale)}</button>
      <button class="btn" type="button" disabled={!saved} onclick={() => saved && (draft = structuredClone($state.snapshot(saved)))}>{t("action.discard", locale)}</button>
      {#if pending.errors.save}<p class="error" role="alert">{pending.errors.save}</p>{/if}
    </div>
  </section>
</div>
