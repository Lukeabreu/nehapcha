import type { DownloadEvent, Update } from "@tauri-apps/plugin-updater";
import { describe, expect, it, vi } from "vitest";
import { Updater } from "./updater.svelte";

function fakeUpdate(version: string, download?: (onEvent: (event: DownloadEvent) => void) => Promise<void>) {
  return {
    version,
    body: `Notes for ${version}`,
    close: vi.fn().mockResolvedValue(undefined),
    downloadAndInstall: vi.fn(download ?? (async () => undefined))
  } as unknown as Update & { close: ReturnType<typeof vi.fn>; downloadAndInstall: ReturnType<typeof vi.fn> };
}

describe("Updater", () => {
  it("reports an unreachable feed as a check error, never as up to date", async () => {
    const updater = new Updater({ check: vi.fn().mockRejectedValue(new Error("404")), relaunch: vi.fn() });

    await updater.check(true);

    expect(updater.phase).toBe("idle");
    expect(updater.checkError).toBe("404");
    expect(updater.checkWasAutomatic).toBe(true);
  });

  it("keeps the update already shown when a later check finds the same version", async () => {
    const first = fakeUpdate("0.2.0");
    const second = fakeUpdate("0.2.0");
    const check = vi.fn().mockResolvedValueOnce(first).mockResolvedValueOnce(second);
    const updater = new Updater({ check, relaunch: vi.fn() });

    await updater.check();
    await updater.check();

    expect(updater.update).toBe(first);
    expect(second.close).toHaveBeenCalledOnce();
    expect(first.close).not.toHaveBeenCalled();
    expect(updater.phase).toBe("available");
  });

  it("downloads with progress, then relaunches", async () => {
    let seen: number | null = null;
    const relaunch = vi.fn().mockResolvedValue(undefined);
    const updater = new Updater({ check: vi.fn(), relaunch });
    const update = fakeUpdate("0.2.0", async (onEvent) => {
      onEvent({ event: "Started", data: { contentLength: 200 } });
      onEvent({ event: "Progress", data: { chunkLength: 50 } });
      seen = updater.percent;
      onEvent({ event: "Progress", data: { chunkLength: 150 } });
      onEvent({ event: "Finished" });
    });
    updater.update = update;
    updater.phase = "available";

    await updater.install();

    expect(seen).toBe(25);
    expect(updater.downloaded).toBe(true);
    expect(relaunch).toHaveBeenCalledOnce();
  });

  it("returns to the offer with the error when installing fails", async () => {
    const relaunch = vi.fn();
    const updater = new Updater({ check: vi.fn(), relaunch });
    updater.update = fakeUpdate("0.2.0", async () => {
      throw new Error("signature mismatch");
    });
    updater.phase = "available";

    await updater.install();

    expect(updater.phase).toBe("available");
    expect(updater.installError).toBe("signature mismatch");
    expect(relaunch).not.toHaveBeenCalled();
  });
});
