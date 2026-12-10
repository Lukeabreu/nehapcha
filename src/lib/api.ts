import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { Locale } from "./i18n";

export type CaptureMode = "screen" | "window";
export type MacroStateName = "stopped" | "running" | "pausePending" | "paused" | "faulted" | "unavailable";
export type HealthStatus = "ok" | "disabled" | "unconfigured" | "degraded" | "error";
export type MouseButton = "Left" | "Right" | "Middle" | "X1" | "X2";
export type RepeatMode = "Once" | "Loop";

export const KEYS = [
  ..."ABCDEFGHIJKLMNOPQRSTUVWXYZ".split(""),
  ...Array.from({ length: 10 }, (_, n) => `Num${n}`),
  ...Array.from({ length: 24 }, (_, n) => `F${n + 1}`),
  ...Array.from({ length: 10 }, (_, n) => `Numpad${n}`),
  "Space", "Enter", "Tab", "Escape", "Backspace", "Delete", "Insert", "Home", "End", "PageUp", "PageDown",
  "Up", "Down", "Left", "Right", "Shift", "Control", "Alt", "LeftShift", "RightShift", "LeftControl",
  "RightControl", "LeftAlt", "RightAlt", "CapsLock", "NumLock", "ScrollLock", "Pause", "PrintScreen"
] as const;
export type Key = (typeof KEYS)[number];
export const MOUSE_BUTTONS: MouseButton[] = ["Left", "Right", "Middle", "X1", "X2"];

/** Mirrors the Rust `MacroAction` serialization (externally tagged). */
export type MacroAction =
  | { key: { key: Key; pressed: boolean } }
  | { mouseButton: { button: MouseButton; pressed: boolean } }
  | { mouseMove: { x: number; y: number; relative: boolean } }
  | { delay: { duration_ms: number } };

export interface MacroDefinition {
  hotkey: string;
  actions: MacroAction[];
  repeat: RepeatMode;
  targetWindow: string | null;
}

export interface MacroStatePayload {
  state: MacroStateName;
  hotkeyError: string | null;
}

export interface MacroSnapshot {
  definition: MacroDefinition;
  state: MacroStatePayload;
}

export interface DetectorStatus {
  running: boolean;
  captchaPresent: boolean;
  sessionId: number | null;
  lastError: string | null;
  /** The configured monitor is gone and the primary one is captured instead. */
  monitorFallback: boolean;
}

export interface CaptchaEventView {
  kind: "appeared" | "gone";
  sessionId: number;
  occurredAtMs: number;
  expiresAtMs: number;
}

export interface CaptchaPayload {
  detector: DetectorStatus;
  event: CaptchaEventView | null;
}

export interface DeviceView {
  id: string;
  pushEnabled: boolean;
}

export interface MobileView {
  available: boolean;
  error: string | null;
  port: number | null;
  interactive: boolean;
  authenticated: number;
  webrtcOpen: number;
  lastWebrtcError: string | null;
  devices: DeviceView[];
}

export interface PairingView {
  payload: string;
  url: string;
  expiresAt: number;
}

export interface HealthView {
  channel: string;
  status: HealthStatus;
  message: string | null;
  droppedAlerts: number;
}

export interface NtfyChannelSummary {
  id: string;
  name: string;
  server: string;
  enabled: boolean;
  maskedTopic: string;
}

export interface NotificationsView {
  phonePush: { enabled: boolean; server: string; phonesWithAlerts: number };
  channels: NtfyChannelSummary[];
  channelsError: string | null;
  telegram: { enabled: boolean; chatIdMasked: string | null; tokenSaved: boolean };
  whatsapp: { available: boolean; enabled: boolean; recipientMasked: string | null };
}

export type WhatsAppEventView =
  | { kind: "qr"; qr: string }
  | { kind: "pairingCode"; code: string }
  | { kind: "ready"; meMasked: string }
  | { kind: "disconnected"; willReconnect: boolean }
  | { kind: "loggedOut" }
  | { kind: "failed"; code: string };

export interface SettingsView {
  locale: Locale;
  sound: { enabled: boolean; volume: number; repeatSeconds: number };
  /** `monitor` is a name from `listMonitors`; `null` is the Windows primary monitor. */
  capture: { mode: CaptureMode; windowTitle: string; intervalMs: number; monitor: string | null };
  streamFps: number;
}

export type InputBackendKind = "sendinput" | "viiper";

export interface InputView {
  backend: InputBackendKind;
  /** False off Windows, where no backend can type. */
  supported: boolean;
  /** Why the chosen backend is not connected; nothing types until it is fixed. */
  error: string | null;
}

export interface MonitorInfo {
  name: string;
  label: string;
  width: number;
  height: number;
  primary: boolean;
}

export interface AppSnapshot {
  settings: SettingsView;
  configWarnings: string[];
  detector: DetectorStatus;
  macro: MacroSnapshot;
  mobile: MobileView;
  input: InputView;
  notifications: NotificationsView;
  health: HealthView[];
  audioError: string | null;
}

/** Hub channel names, as `notification_test` and the health list use them. */
export type ChannelName = "ntfy" | "ntfy-channels" | "telegram" | "whatsapp";

export const getSnapshot = () => invoke<AppSnapshot>("app_snapshot");

export const getSettings = () => invoke<SettingsView>("settings_get");
export const updateSettings = (settings: SettingsView) => invoke<SettingsView>("settings_update", { settings });
export const testSound = () => invoke<void>("sound_test");
export const stopSound = () => invoke<void>("sound_stop");

export const getInput = () => invoke<InputView>("input_get");
export const setInputBackend = (backend: InputBackendKind) => invoke<InputView>("input_set_backend", { backend });
export const listMonitors = () => invoke<MonitorInfo[]>("capture_monitors");
export const getDetectorStatus = () => invoke<DetectorStatus>("detector_status");
export const startDetector = () => invoke<DetectorStatus>("detector_start");
export const stopDetector = () => invoke<DetectorStatus>("detector_stop");

export const getMacro = () => invoke<MacroSnapshot>("macro_get");
export const saveMacro = (definition: MacroDefinition) => invoke<MacroSnapshot>("macro_save", { definition });
export const startMacro = () => invoke<MacroStatePayload>("macro_start");
export const pauseMacro = () => invoke<MacroStatePayload>("macro_pause");
export const resumeMacro = () => invoke<MacroStatePayload>("macro_resume");
export const stopMacro = () => invoke<MacroStatePayload>("macro_stop");

export const getMobileStatus = () => invoke<MobileView>("mobile_status");
export const createPairingOffer = () => invoke<PairingView>("mobile_pairing_offer");
export const revokeDevice = (deviceId: string) => invoke<MobileView>("mobile_revoke", { deviceId });
export const setInteractive = (interactive: boolean) => invoke<MobileView>("mobile_set_interactive", { interactive });

export const getNotifications = () => invoke<NotificationsView>("notifications_get");
export const getHealth = () => invoke<HealthView[]>("notification_health");
export const testChannel = (channel: ChannelName) => invoke<HealthView[]>("notification_test", { channel });
export const configurePhonePush = (enabled: boolean, server: string) =>
  invoke<NotificationsView>("phone_push_configure", { enabled, server });
export const createNtfyChannel = (name: string, server: string) =>
  invoke<NotificationsView>("ntfy_channel_create", { name, server });
export const rotateNtfyChannel = (id: string) => invoke<NotificationsView>("ntfy_channel_rotate", { id });
export const removeNtfyChannel = (id: string) => invoke<NotificationsView>("ntfy_channel_remove", { id });
export const setNtfyChannelEnabled = (id: string, enabled: boolean) =>
  invoke<NotificationsView>("ntfy_channel_set_enabled", { id, enabled });
export const ntfySubscribeUrl = (id: string) => invoke<string>("ntfy_channel_subscribe_url", { id });
export const setTelegramToken = (token: string) => invoke<NotificationsView>("telegram_set_token", { token });
export const clearTelegramToken = () => invoke<NotificationsView>("telegram_clear_token");
export const verifyTelegram = () => invoke<NotificationsView>("telegram_verify");
export const configureTelegram = (enabled: boolean, chatId: string | null) =>
  invoke<NotificationsView>("telegram_configure", { enabled, chatId });
export const configureWhatsApp = (enabled: boolean, recipient: string | null) =>
  invoke<NotificationsView>("whatsapp_configure", { enabled, recipient });
export const whatsappPairQr = () => invoke<void>("whatsapp_pair_qr");
export const whatsappPairCode = (phone: string) => invoke<void>("whatsapp_pair_code", { phone });
export const whatsappLogout = () => invoke<NotificationsView>("whatsapp_logout");

export interface RuntimeEvents {
  "captcha://event": CaptchaPayload;
  "macro://state": MacroStatePayload;
  "mobile://state": MobileView;
  "notification://health": HealthView[];
  "audio://error": { message: string };
  "whatsapp://event": WhatsAppEventView;
}

export function onEvent<E extends keyof RuntimeEvents>(
  event: E,
  handler: (payload: RuntimeEvents[E]) => void
): Promise<UnlistenFn> {
  return listen<RuntimeEvents[E]>(event, (message) => handler(message.payload));
}

export function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}
