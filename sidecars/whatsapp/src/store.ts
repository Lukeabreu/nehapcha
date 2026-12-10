import { chmod, mkdir, readdir, rm } from "node:fs/promises";
import { join } from "node:path";
import { useMultiFileAuthState } from "baileys";
import type { AuthenticationState } from "baileys";

export interface AuthSession {
  state: AuthenticationState;
  saveCreds: () => Promise<void>;
  // Stops further writes and waits for the in-flight ones, so a wipe cannot be undone by a late save.
  close: () => Promise<void>;
}

async function ensureDir(dir: string): Promise<void> {
  await mkdir(dir, { recursive: true, mode: 0o700 });
  if (process.platform !== "win32") await chmod(dir, 0o700);
}

// useMultiFileAuthState writes each file as tmp + rename and keeps a .bak of the previous one.
export async function openAuth(dir: string): Promise<AuthSession> {
  await ensureDir(dir);
  const base = await useMultiFileAuthState(dir);
  let closed = false;
  const inflight = new Set<Promise<unknown>>();

  const track = <T>(work: Promise<T>): Promise<T> => {
    inflight.add(work);
    const done = () => inflight.delete(work);
    work.then(done, done);
    return work;
  };

  return {
    state: {
      creds: base.state.creds,
      keys: {
        get: (type, ids) => base.state.keys.get(type, ids),
        set: async (data) => {
          if (closed) return;
          await track(Promise.resolve(base.state.keys.set(data)));
        },
      },
    },
    saveCreds: async () => {
      if (closed) return;
      await track(base.saveCreds());
    },
    close: async () => {
      closed = true;
      await Promise.allSettled([...inflight]);
    },
  };
}

export async function wipeAuth(dir: string): Promise<void> {
  const entries = await readdir(dir).catch(() => [] as string[]);
  await Promise.all(entries.map((entry) => rm(join(dir, entry), { recursive: true, force: true })));
}
