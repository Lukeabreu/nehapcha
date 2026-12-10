import { WhatsAppSession } from "./baileys.js";
import { LineReader, parseLine, serialize } from "./ipc.js";
import type { Command, SidecarEvent } from "./ipc.js";
import { log } from "./log.js";

declare const __SIDECAR_VERSION__: string;
const VERSION = typeof __SIDECAR_VERSION__ === "string" ? __SIDECAR_VERSION__ : "dev";

// stdout is the protocol channel: anything a dependency prints with console.* goes to stderr instead.
console.log = console.info = console.debug = (...args: unknown[]) => console.error(...args);

function emit(event: SidecarEvent): void {
  process.stdout.write(serialize(event));
}

function readAuthDir(argv: string[]): string | null {
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--auth-dir") return argv[i + 1] || null;
    if (arg?.startsWith("--auth-dir=")) return arg.slice("--auth-dir=".length) || null;
  }
  return null;
}

async function main(): Promise<void> {
  const authDir = readAuthDir(process.argv.slice(2));
  if (authDir === null) {
    process.stderr.write("usage: whatsapp-sidecar --auth-dir <directory>\n");
    process.exit(2);
  }

  const session = new WhatsAppSession(authDir, emit);
  let shuttingDown = false;

  const shutdown = async (): Promise<void> => {
    if (shuttingDown) return;
    shuttingDown = true;
    await session.shutdown();
    // Pipes on macOS write asynchronously; exiting before the callback truncates the last events.
    await new Promise<void>((resolve) => process.stdout.write("", () => resolve()));
    process.exit(0);
  };

  // pair, logout and shutdown change the session's lifecycle, so they run one at a time in arrival order;
  // send and health stay immediate.
  let lifecycle: Promise<void> = Promise.resolve();
  const serial = (work: () => Promise<void>): Promise<void> => {
    const run = lifecycle.then(work);
    lifecycle = run.catch(() => undefined);
    return run;
  };

  const handle = (command: Command): Promise<void> => {
    switch (command.cmd) {
      case "pair":
        return serial(() => session.pair(command.id, command.method, command.method === "code" ? command.phone : null));
      case "send":
        session.send(command.id, command.jid, command.text, command.expiresAtMs);
        return Promise.resolve();
      case "health":
        emit({ event: "health", id: command.id, ...session.health() });
        return Promise.resolve();
      case "logout":
        return serial(() => session.logout(command.id));
      case "shutdown":
        return serial(shutdown);
    }
  };

  const reader = new LineReader(
    (line) => {
      const parsed = parseLine(line);
      if (!parsed.ok) {
        emit({ event: "error", id: parsed.id, code: parsed.code, message: parsed.message });
        return;
      }
      handle(parsed.command).catch(() => {
        log.error("command failed");
        emit({ event: "error", id: parsed.command.id, code: "internal", message: "command failed" });
      });
    },
    () => emit({ event: "error", id: null, code: "invalid_command", message: "line too long" }),
  );

  emit({ event: "started", version: VERSION });
  const started = serial(() => session.start());

  process.stdin.setEncoding("utf8");
  process.stdin.on("data", (chunk: string) => reader.push(chunk));
  process.stdin.on("end", () => {
    reader.end();
    void shutdown();
  });
  process.stdout.on("error", () => void shutdown());
  process.on("SIGINT", () => void shutdown());
  process.on("SIGTERM", () => void shutdown());
  process.on("unhandledRejection", () => log.warn("unhandled rejection"));
  process.on("uncaughtException", () => {
    log.error("uncaught exception");
    emit({ event: "error", id: null, code: "internal", message: "uncaught exception" });
    process.exit(1);
  });

  await started;
}

main().catch(() => {
  log.error("fatal startup error");
  process.exit(1);
});
