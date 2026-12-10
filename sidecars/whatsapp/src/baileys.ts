import makeWASocket, { DisconnectReason } from "baileys";
import type { ConnectionState, WASocket } from "baileys";
import type { ErrorCode, HealthState, SidecarEvent } from "./ipc.js";
import { log } from "./log.js";
import { openAuth, wipeAuth } from "./store.js";
import type { AuthSession } from "./store.js";

const BACKOFF_MS = [1_000, 2_000, 5_000, 10_000, 30_000];
const MAX_QUEUE = 10;
const SEND_TIMEOUT_MS = 15_000;
const PAIRING_CODE_TIMEOUT_MS = 20_000;
const LOGOUT_TIMEOUT_MS = 10_000;
const SHUTDOWN_TIMEOUT_MS = 5_000;

class TimeoutError extends Error {}

function withTimeout<T>(work: Promise<T>, ms: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(new TimeoutError()), ms);
    work.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error: unknown) => {
        clearTimeout(timer);
        reject(error);
      },
    );
  });
}

function statusCodeOf(error: unknown): number | undefined {
  const code = (error as { output?: { statusCode?: number } } | undefined)?.output?.statusCode;
  return typeof code === "number" ? code : undefined;
}

function maskNumber(raw: string | undefined): string {
  const digits = (raw ?? "").split(/[:@]/)[0]?.replace(/\D/g, "") ?? "";
  if (digits.length <= 6) return "***";
  return `${digits.slice(0, 2)}${"*".repeat(digits.length - 6)}${digits.slice(-4)}`;
}

interface PendingPair {
  id: string;
  phone: string | null;
  codeRequested: boolean;
}

interface QueuedSend {
  id: string;
  jid: string;
  text: string;
  expiresAtMs: number | null;
}

export class WhatsAppSession {
  private sock: WASocket | null = null;
  private auth: AuthSession | null = null;
  // Bumped on every (re)connect and teardown; events from older sockets compare against it and are dropped.
  private generation = 0;
  private state: HealthState = "idle";
  private paired = false;
  private pending: PendingPair | null = null;
  private queue: QueuedSend[] = [];
  private draining = false;
  private backoffIndex = 0;
  private reconnectTimer: NodeJS.Timeout | null = null;
  private sweepTimer: NodeJS.Timeout | null = null;
  private stopped = false;

  constructor(
    private readonly authDir: string,
    private readonly emit: (event: SidecarEvent) => void,
  ) {}

  async start(): Promise<void> {
    const probe = await openAuth(this.authDir);
    this.paired = probe.state.creds.registered === true;
    await probe.close();
    if (this.paired) await this.connect();
  }

  health(): { state: HealthState; queued: number } {
    return { state: this.state, queued: this.queue.length };
  }

  async pair(id: string, method: "qr" | "code", phone: string | null): Promise<void> {
    if (this.paired) {
      this.error(id, "invalid_command", "already paired; logout first");
      return;
    }
    this.pending = { id, phone: method === "code" ? phone : null, codeRequested: false };
    // A failed pairing-code attempt leaves creds.me set without being registered; start from a clean slate.
    await this.detach();
    await wipeAuth(this.authDir);
    await this.connect();
  }

  send(id: string, jid: string, text: string, expiresAtMs: number | null): void {
    if (expiresAtMs !== null && expiresAtMs <= Date.now()) {
      this.error(id, "expired", "alert already expired");
      return;
    }
    const canQueue =
      this.pending === null &&
      (this.state === "ready" ||
        this.state === "connecting" ||
        (this.state === "disconnected" && this.reconnectTimer !== null));
    if (!canQueue) {
      this.error(id, "not_connected", "whatsapp is not connected");
      return;
    }
    if (this.queue.length >= MAX_QUEUE) {
      const dropped = this.queue.shift();
      if (dropped) this.error(dropped.id, "not_connected", "send queue full; dropped oldest");
    }
    this.queue.push({ id, jid, text, expiresAtMs });
    this.ensureSweep();
    void this.drain();
  }

  async logout(id: string): Promise<void> {
    const wasReady = this.state === "ready";
    const held = this.release();
    if (held.sock && wasReady) {
      await withTimeout(held.sock.logout(), LOGOUT_TIMEOUT_MS).catch(() => log.warn("logout request failed"));
    }
    await this.dispose(held);
    await wipeAuth(this.authDir);
    this.paired = false;
    this.pending = null;
    this.state = "logged_out";
    this.flushQueue("not_connected", "logged out");
    this.emit({ event: "logged_out", id });
  }

  async shutdown(): Promise<void> {
    this.stopped = true;
    const held = this.release();
    this.flushQueue("not_connected", "shutting down");
    if (this.sweepTimer) clearInterval(this.sweepTimer);
    await withTimeout(this.dispose(held), SHUTDOWN_TIMEOUT_MS).catch(() => log.warn("shutdown timed out"));
  }

  private error(id: string | null, code: ErrorCode, message: string): void {
    this.emit({ event: "error", id, code, message });
  }

  // Synchronously orphans the current socket: its events are ignored from here on.
  private release(): { sock: WASocket | null; auth: AuthSession | null } {
    this.generation++;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    const held = { sock: this.sock, auth: this.auth };
    this.sock = null;
    this.auth = null;
    return held;
  }

  // The auth session closes only after the socket ends, so pending credential writes settle before a wipe.
  private async dispose(held: { sock: WASocket | null; auth: AuthSession | null }): Promise<void> {
    try {
      await held.sock?.end(undefined);
    } catch {
      log.warn("socket close failed");
    }
    await held.auth?.close();
  }

  private async detach(): Promise<void> {
    await this.dispose(this.release());
  }

  private async connect(): Promise<void> {
    if (this.stopped) return;
    await this.detach();
    const gen = this.generation;
    const auth = await openAuth(this.authDir);
    if (gen !== this.generation || this.stopped) {
      await auth.close();
      return;
    }
    this.state = this.pending ? "qr" : "connecting";
    const sock = makeWASocket({
      auth: auth.state,
      logger: log,
      markOnlineOnConnect: false,
      syncFullHistory: false,
      shouldSyncHistoryMessage: () => false,
      getMessage: async () => undefined,
    });
    this.sock = sock;
    this.auth = auth;

    sock.ev.on("creds.update", () => {
      auth.saveCreds().catch(() => log.warn("failed to save credentials"));
    });
    sock.ev.on("connection.update", (update) => {
      if (gen !== this.generation) return;
      this.onConnectionUpdate(gen, sock, auth, update);
    });
  }

  private onConnectionUpdate(
    gen: number,
    sock: WASocket,
    auth: AuthSession,
    update: Partial<ConnectionState>,
  ): void {
    if (update.qr && this.pending) {
      this.state = "qr";
      if (this.pending.phone === null) {
        this.emit({ event: "qr", id: this.pending.id, qr: update.qr });
      } else if (!this.pending.codeRequested) {
        this.pending.codeRequested = true;
        void this.requestCode(gen, sock, this.pending.id, this.pending.phone);
      }
    }
    if (update.connection === "open") {
      this.state = "ready";
      this.paired = true;
      this.pending = null;
      this.backoffIndex = 0;
      const me = auth.state.creds.me;
      this.emit({ event: "ready", me: maskNumber(me?.phoneNumber ?? me?.id) });
      void this.drain();
    }
    if (update.connection === "close") {
      void this.onClosed(gen, auth, statusCodeOf(update.lastDisconnect?.error));
    }
  }

  private async requestCode(gen: number, sock: WASocket, id: string, phone: string): Promise<void> {
    try {
      const code = await withTimeout(sock.requestPairingCode(phone), PAIRING_CODE_TIMEOUT_MS);
      if (gen !== this.generation) return;
      const formatted = code.length === 8 ? `${code.slice(0, 4)}-${code.slice(4)}` : code;
      this.emit({ event: "pairing_code", id, code: formatted });
    } catch (error) {
      if (gen !== this.generation) return;
      this.pending = null;
      this.state = "idle";
      this.error(
        id,
        error instanceof TimeoutError ? "timeout" : "internal",
        "pairing code request failed",
      );
      await this.detach();
      await wipeAuth(this.authDir);
    }
  }

  private async onClosed(gen: number, auth: AuthSession, statusCode: number | undefined): Promise<void> {
    const registered = auth.state.creds.registered === true;
    await this.detach();
    if (gen + 1 !== this.generation) return;

    if (statusCode === DisconnectReason.loggedOut) {
      await this.handleLoggedOut();
      return;
    }
    if (statusCode === DisconnectReason.restartRequired) {
      // WhatsApp closes the socket right after a successful pairing; credentials are already saved.
      await this.connect();
      return;
    }
    const reason = statusCode === undefined ? "unknown" : String(statusCode);
    if (!registered) {
      const pending = this.pending;
      this.pending = null;
      this.paired = false;
      this.state = "disconnected";
      if (pending) this.error(pending.id, "timeout", "pairing expired or failed");
      this.emit({ event: "disconnected", reason, will_reconnect: false });
      await wipeAuth(this.authDir);
      return;
    }
    this.state = "disconnected";
    this.emit({ event: "disconnected", reason, will_reconnect: true });
    this.scheduleReconnect();
  }

  private scheduleReconnect(): void {
    if (this.stopped || this.reconnectTimer) return;
    this.state = "disconnected";
    const delay = BACKOFF_MS[Math.min(this.backoffIndex, BACKOFF_MS.length - 1)] ?? 30_000;
    this.backoffIndex++;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.state = "connecting";
      this.connect().catch(() => {
        log.warn("reconnect failed");
        this.scheduleReconnect();
      });
    }, delay);
  }

  private async handleLoggedOut(): Promise<void> {
    await wipeAuth(this.authDir);
    this.paired = false;
    const pending = this.pending;
    this.pending = null;
    this.state = "logged_out";
    if (pending) this.error(pending.id, "internal", "session rejected by whatsapp");
    this.flushQueue("not_connected", "logged out");
    this.emit({ event: "logged_out" });
  }

  private flushQueue(code: ErrorCode, message: string): void {
    const items = this.queue;
    this.queue = [];
    for (const item of items) this.error(item.id, code, message);
  }

  private ensureSweep(): void {
    if (this.sweepTimer) return;
    this.sweepTimer = setInterval(() => {
      const now = Date.now();
      this.queue = this.queue.filter((item) => {
        if (item.expiresAtMs !== null && item.expiresAtMs <= now) {
          this.error(item.id, "expired", "alert expired before it could be sent");
          return false;
        }
        return true;
      });
      if (this.queue.length === 0 && this.sweepTimer) {
        clearInterval(this.sweepTimer);
        this.sweepTimer = null;
      }
    }, 1_000);
    this.sweepTimer.unref();
  }

  private async drain(): Promise<void> {
    if (this.draining) return;
    this.draining = true;
    try {
      while (this.state === "ready" && this.sock && this.queue.length > 0) {
        const item = this.queue.shift();
        if (!item) break;
        if (item.expiresAtMs !== null && item.expiresAtMs <= Date.now()) {
          this.error(item.id, "expired", "alert expired before it could be sent");
          continue;
        }
        try {
          await withTimeout(this.sock.sendMessage(item.jid, { text: item.text }), SEND_TIMEOUT_MS);
          this.emit({ event: "sent", id: item.id });
        } catch (error) {
          if (error instanceof TimeoutError) {
            this.error(item.id, "timeout", "send timed out");
          } else if (this.state !== "ready") {
            this.error(item.id, "not_connected", "connection lost while sending");
          } else {
            const status = statusCodeOf(error);
            this.error(item.id, "internal", status ? `send failed (status ${status})` : "send failed");
          }
        }
      }
    } finally {
      this.draining = false;
    }
  }
}
