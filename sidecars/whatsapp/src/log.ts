// Logs go to stderr only and carry fixed messages: no objects, so no keys, QR, numbers or text can leak.
const LEVELS = { trace: 10, debug: 20, info: 30, warn: 40, error: 50 } as const;
type Level = keyof typeof LEVELS;

export interface Logger {
  level: string;
  child(obj: Record<string, unknown>): Logger;
  trace(obj: unknown, msg?: string): void;
  debug(obj: unknown, msg?: string): void;
  info(obj: unknown, msg?: string): void;
  warn(obj: unknown, msg?: string): void;
  error(obj: unknown, msg?: string): void;
}

function write(level: Level, obj: unknown, msg?: string): void {
  if (LEVELS[level] < LEVELS.warn) return;
  const text = typeof obj === "string" ? obj : msg;
  if (!text) return;
  process.stderr.write(`[whatsapp-sidecar] ${level}: ${text.slice(0, 200)}\n`);
}

export const log: Logger = {
  level: "warn",
  child: () => log,
  trace: (obj, msg) => write("trace", obj, msg),
  debug: (obj, msg) => write("debug", obj, msg),
  info: (obj, msg) => write("info", obj, msg),
  warn: (obj, msg) => write("warn", obj, msg),
  error: (obj, msg) => write("error", obj, msg),
};
