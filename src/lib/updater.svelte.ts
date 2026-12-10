import { relaunch } from "@tauri-apps/plugin-process";
import { check, type DownloadEvent, type Update } from "@tauri-apps/plugin-updater";
import { errorText } from "./api";

export type UpdatePhase = "idle" | "checking" | "upToDate" | "available" | "installing";

export interface UpdaterDeps {
  check: () => Promise<Update | null>;
  relaunch: () => Promise<void>;
}

/**
 * Checks the release feed and installs a new version only when `install` is called, which the UI
 * does after the user confirms. "upToDate" means the check succeeded and found nothing; an
 * unreachable feed is a check error, never "up to date".
 */
export class Updater {
  phase = $state<UpdatePhase>("idle");
  update = $state.raw<Update | null>(null);
  checkError = $state<string | null>(null);
  /** An automatic check that fails is shown quietly in Settings, never as an alert. */
  checkWasAutomatic = $state(false);
  installError = $state<string | null>(null);
  received = $state(0);
  total = $state<number | null>(null);
  downloaded = $state(false);
  /** The server may not announce the size, and then there is no percentage to show. */
  percent = $derived(
    this.downloaded ? 100 : this.total ? Math.min(100, Math.floor((this.received / this.total) * 100)) : null
  );

  readonly #deps: UpdaterDeps;

  constructor(deps: UpdaterDeps = { check, relaunch }) {
    this.#deps = deps;
  }

  async check(automatic = false): Promise<void> {
    if (this.phase === "checking" || this.phase === "installing") return;
    this.phase = "checking";
    this.checkError = null;
    this.checkWasAutomatic = automatic;
    try {
      const found = await this.#deps.check();
      const previous = this.update;
      if (found && previous && found.version === previous.version) {
        // Each answer holds a resource in Rust; the one already shown is kept.
        void found.close().catch(() => undefined);
      } else {
        this.update = found;
        if (previous) void previous.close().catch(() => undefined);
      }
      this.phase = this.update ? "available" : "upToDate";
    } catch (error) {
      this.checkError = errorText(error);
      this.phase = this.update ? "available" : "idle";
    }
  }

  async install(): Promise<void> {
    const update = this.update;
    if (!update || this.phase !== "available") return;
    this.phase = "installing";
    this.installError = null;
    this.received = 0;
    this.total = null;
    this.downloaded = false;
    try {
      // On Windows the installer closes the app and starts it again, so this call does not
      // return there when it succeeds.
      await update.downloadAndInstall((event) => this.#onDownload(event));
      await this.#deps.relaunch();
    } catch (error) {
      this.installError = errorText(error);
      this.phase = "available";
    }
  }

  #onDownload(event: DownloadEvent): void {
    switch (event.event) {
      case "Started":
        this.received = 0;
        this.total = event.data.contentLength ?? null;
        break;
      case "Progress":
        this.received += event.data.chunkLength;
        break;
      case "Finished":
        this.downloaded = true;
        break;
    }
  }
}

export const updater = new Updater();
