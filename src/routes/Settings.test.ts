import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../lib/api";
import { audioError } from "../lib/stores/runtime";
import { updater } from "../lib/updater.svelte";
import Settings from "./Settings.svelte";

vi.mock("../lib/api", { spy: true });
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));

const settings: api.SettingsView = {
  locale: "en",
  sound: { enabled: true, volume: 50, repeatSeconds: 10 },
  capture: { mode: "screen", windowTitle: "AION2", intervalMs: 500, monitor: null },
  streamFps: 5
};

function fakeUpdate(version: string) {
  return {
    version,
    body: "Faster detector",
    close: vi.fn().mockResolvedValue(undefined),
    downloadAndInstall: vi.fn().mockResolvedValue(undefined)
  } as unknown as Update;
}

describe("Settings", () => {
  beforeEach(() => {
    audioError.set(null);
    updater.phase = "idle";
    updater.update = null;
    updater.checkError = null;
    updater.checkWasAutomatic = false;
    updater.installError = null;
    updater.downloaded = false;
  });

  it("saves the edited copy and passes on only what Rust returned", async () => {
    const stored = { ...settings, sound: { ...settings.sound, volume: 75 } };
    vi.mocked(api.updateSettings).mockResolvedValue(stored);
    const onSaved = vi.fn();
    const user = userEvent.setup();
    const { container } = render(Settings, { locale: "en", settings, version: "0.1.0", onSaved });

    await fireEvent.input(screen.getByLabelText(/^Volume/), { target: { value: "80" } });
    expect(onSaved).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(api.updateSettings).toHaveBeenCalledWith({ ...settings, sound: { ...settings.sound, volume: 80 } });
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith(stored));
    expect(await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).toHaveProperty("violations", []);
  });

  it("changes the language through Rust and shows a refusal next to the control", async () => {
    vi.mocked(api.updateSettings).mockRejectedValueOnce("settings file is read-only");
    const onSaved = vi.fn();
    const user = userEvent.setup();
    render(Settings, { locale: "en", settings, onSaved });

    await user.selectOptions(screen.getByRole("combobox", { name: "Language" }), "pt-BR");

    expect(api.updateSettings).toHaveBeenCalledWith({ ...settings, locale: "pt-BR" });
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("settings file is read-only");
    expect(alert.closest("section")).toContainElement(screen.getByRole("combobox", { name: "Language" }));
    expect(onSaved).not.toHaveBeenCalled();
  });

  it("asks before installing an update and moves focus with the question", async () => {
    const update = fakeUpdate("0.2.0");
    vi.mocked(check).mockResolvedValue(update);
    vi.mocked(relaunch).mockResolvedValue(undefined);
    const user = userEvent.setup();
    const { container } = render(Settings, { locale: "en", settings, version: "0.1.0", onSaved: vi.fn() });

    await user.click(screen.getByRole("button", { name: "Check for updates" }));
    expect(await screen.findByText("New version available: 0.2.0")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Install and restart…" }));
    expect(screen.getByText(/Nehapcha will close/)).toHaveFocus();
    expect(update.downloadAndInstall).not.toHaveBeenCalled();
    expect(await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).toHaveProperty("violations", []);

    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Install and restart…" })).toHaveFocus());
    expect(update.downloadAndInstall).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Install and restart…" }));
    await user.click(screen.getByRole("button", { name: "Install now" }));
    await waitFor(() => expect(relaunch).toHaveBeenCalledOnce());
    expect(update.downloadAndInstall).toHaveBeenCalledOnce();
  });

  it("keeps a failed automatic check quiet but alerts on a failed manual one", async () => {
    vi.mocked(check).mockRejectedValue(new Error("feed unreachable"));
    const user = userEvent.setup();
    render(Settings, { locale: "en", settings, onSaved: vi.fn() });

    await updater.check(true);
    expect(await screen.findByText(/The automatic update check failed: feed unreachable/)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText("You already have the latest version.")).toBeNull();

    await user.click(screen.getByRole("button", { name: "Check for updates" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not check for updates: feed unreachable");
  });
});
