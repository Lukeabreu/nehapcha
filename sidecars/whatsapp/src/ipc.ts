export type ErrorCode =
  | "not_connected"
  | "invalid_recipient"
  | "invalid_command"
  | "expired"
  | "timeout"
  | "internal";

export type HealthState =
  | "idle"
  | "connecting"
  | "qr"
  | "ready"
  | "disconnected"
  | "logged_out";

export type Command =
  | { cmd: "pair"; id: string; method: "qr" }
  | { cmd: "pair"; id: string; method: "code"; phone: string }
  | { cmd: "send"; id: string; jid: string; text: string; expiresAtMs: number | null }
  | { cmd: "health"; id: string }
  | { cmd: "logout"; id: string }
  | { cmd: "shutdown"; id: string };

export type SidecarEvent =
  | { event: "started"; version: string }
  | { event: "qr"; id: string | null; qr: string }
  | { event: "pairing_code"; id: string | null; code: string }
  | { event: "sent"; id: string }
  | { event: "health"; id: string; state: HealthState; queued: number }
  | { event: "ready"; me: string }
  | { event: "disconnected"; reason: string; will_reconnect: boolean }
  | { event: "logged_out"; id?: string }
  | { event: "error"; id: string | null; code: ErrorCode; message: string };

export type ParseResult =
  | { ok: true; command: Command }
  | { ok: false; id: string | null; code: ErrorCode; message: string };

export const MAX_LINE_BYTES = 64 * 1024;
export const MAX_TEXT_CHARS = 1000;

const PHONE_RE = /^\d{8,15}$/;
const GROUP_JID_RE = /^\d+(-\d+)?@g\.us$/;

export function toJid(to: unknown): string | null {
  if (typeof to !== "string") return null;
  if (PHONE_RE.test(to)) return `${to}@s.whatsapp.net`;
  if (GROUP_JID_RE.test(to)) return to;
  return null;
}

export function serialize(event: SidecarEvent): string {
  return `${JSON.stringify(event)}\n`;
}

function invalid(id: string | null, message: string, code: ErrorCode = "invalid_command"): ParseResult {
  return { ok: false, id, code, message };
}

export function parseLine(line: string): ParseResult {
  let raw: unknown;
  try {
    raw = JSON.parse(line);
  } catch {
    return invalid(null, "line is not valid JSON");
  }
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return invalid(null, "command must be a JSON object");
  }
  const obj = raw as Record<string, unknown>;
  const id = typeof obj.id === "string" && obj.id.length > 0 && obj.id.length <= 128 ? obj.id : null;
  if (id === null) return invalid(null, "missing or invalid id");

  switch (obj.cmd) {
    case "pair": {
      if (obj.method === "qr") return { ok: true, command: { cmd: "pair", id, method: "qr" } };
      if (obj.method === "code") {
        if (typeof obj.phone !== "string" || !PHONE_RE.test(obj.phone)) {
          return invalid(id, "phone must be 8 to 15 digits");
        }
        return { ok: true, command: { cmd: "pair", id, method: "code", phone: obj.phone } };
      }
      return invalid(id, "method must be qr or code");
    }
    case "send": {
      const jid = toJid(obj.to);
      if (jid === null) return invalid(id, "recipient must be 8-15 digits or a group JID", "invalid_recipient");
      if (typeof obj.text !== "string") return invalid(id, "text must be a string");
      const length = Array.from(obj.text).length;
      if (length === 0 || length > MAX_TEXT_CHARS) {
        return invalid(id, `text must have 1 to ${MAX_TEXT_CHARS} characters`);
      }
      let expiresAtMs: number | null = null;
      if (obj.expires_at_ms !== undefined && obj.expires_at_ms !== null) {
        if (typeof obj.expires_at_ms !== "number" || !Number.isFinite(obj.expires_at_ms)) {
          return invalid(id, "expires_at_ms must be a number");
        }
        expiresAtMs = obj.expires_at_ms;
      }
      return { ok: true, command: { cmd: "send", id, jid, text: obj.text, expiresAtMs } };
    }
    case "health":
    case "logout":
    case "shutdown":
      return { ok: true, command: { cmd: obj.cmd, id } };
    default:
      return invalid(id, "unknown cmd");
  }
}

// Splits stdin chunks into lines; a line over the cap is dropped whole and reported once.
export class LineReader {
  private buffer = "";
  private discarding = false;

  constructor(
    private readonly onLine: (line: string) => void,
    private readonly onOverflow: () => void,
  ) {}

  push(chunk: string): void {
    this.buffer += chunk;
    let index: number;
    while ((index = this.buffer.indexOf("\n")) !== -1) {
      const line = this.buffer.slice(0, index);
      this.buffer = this.buffer.slice(index + 1);
      if (this.discarding) {
        this.discarding = false;
        continue;
      }
      if (Buffer.byteLength(line) > MAX_LINE_BYTES) {
        this.onOverflow();
        continue;
      }
      const trimmed = line.trim();
      if (trimmed.length > 0) this.onLine(trimmed);
    }
    if (!this.discarding && this.buffer.length > MAX_LINE_BYTES) {
      this.discarding = true;
      this.buffer = "";
      this.onOverflow();
    } else if (this.discarding) {
      this.buffer = "";
    }
  }

  end(): void {
    const rest = this.buffer.trim();
    this.buffer = "";
    if (!this.discarding && rest.length > 0) this.onLine(rest);
  }
}
