import { writable } from "svelte/store";
import * as api from "../api";

/** State that only the Rust core changes; the UI reads it and never writes it optimistically. */
export const detector = writable<api.DetectorStatus | null>(null);
export const lastCaptcha = writable<api.CaptchaEventView | null>(null);
export const macroState = writable<api.MacroStatePayload | null>(null);
export const mobile = writable<api.MobileView | null>(null);
export const health = writable<api.HealthView[]>([]);
export const audioError = writable<string | null>(null);
export const whatsappEvent = writable<api.WhatsAppEventView | null>(null);
export const loadError = writable<string | null>(null);

/** Applies one snapshot, for the first render and after a reload. */
export function applySnapshot(snapshot: api.AppSnapshot): void {
  detector.set(snapshot.detector);
  macroState.set(snapshot.macro.state);
  mobile.set(snapshot.mobile);
  health.set(snapshot.health);
  audioError.set(snapshot.audioError);
}

/** Subscribes to every Rust event; the returned function unsubscribes. */
export async function connectRuntime(): Promise<() => void> {
  const unlisten = await Promise.all([
    api.onEvent("captcha://event", (payload) => {
      detector.set(payload.detector);
      if (payload.event) lastCaptcha.set(payload.event);
    }),
    api.onEvent("macro://state", (payload) => macroState.set(payload)),
    api.onEvent("mobile://state", (payload) => mobile.set(payload)),
    api.onEvent("notification://health", (payload) => health.set(payload)),
    api.onEvent("audio://error", (payload) => audioError.set(payload.message)),
    api.onEvent("whatsapp://event", (payload) => whatsappEvent.set(payload))
  ]);
  return () => unlisten.forEach((stop) => stop());
}
