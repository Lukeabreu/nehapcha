import { render, screen, waitFor } from "@testing-library/svelte";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../lib/api";
import { macroState } from "../lib/stores/runtime";
import Macro from "./Macro.svelte";

vi.mock("../lib/api", { spy: true });

const definition: api.MacroDefinition = {
  hotkey: "F10",
  actions: [{ key: { key: "A", pressed: true } }, { key: { key: "A", pressed: false } }],
  repeat: "Once",
  targetWindow: null
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("Macro", () => {
  beforeEach(() => {
    vi.mocked(api.getMacro).mockResolvedValue({ definition, state: { state: "stopped", hotkeyError: null } });
    macroState.set({ state: "stopped", hotkeyError: null });
  });

  it("shows the state Rust reports, not the one a click asked for", async () => {
    const answer = deferred<api.MacroStatePayload>();
    vi.mocked(api.startMacro).mockReturnValue(answer.promise);
    const user = userEvent.setup();
    const { container } = render(Macro, { locale: "en" });

    const start = screen.getByRole("button", { name: "Start" });
    await user.click(start);
    expect(api.startMacro).toHaveBeenCalledOnce();
    expect(start).toHaveAttribute("aria-busy", "true");
    expect(screen.getByRole("status")).toHaveTextContent("Stopped");

    macroState.set({ state: "running", hotkeyError: null });
    answer.resolve({ state: "running", hotkeyError: null });
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Running"));
    expect(screen.getByRole("button", { name: "Start" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Pause" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Resume" })).toBeDisabled();
    expect(await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).toHaveProperty("violations", []);
  });

  it("shows a refused command as an alert and keeps the reported state", async () => {
    vi.mocked(api.startMacro).mockRejectedValue("macro is faulted");
    const user = userEvent.setup();
    render(Macro, { locale: "en" });

    await user.click(screen.getByRole("button", { name: "Start" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("macro is faulted");
    expect(screen.getByRole("status")).toHaveTextContent("Stopped");
  });

  it("only allows resuming from a pause, never on its own", () => {
    macroState.set({ state: "paused", hotkeyError: null });
    render(Macro, { locale: "en" });

    expect(screen.getByRole("button", { name: "Resume" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Start" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Pause" })).toBeDisabled();
    expect(api.resumeMacro).not.toHaveBeenCalled();
  });

  it("records the hotkey from the keyboard and saves a blank target window as none", async () => {
    vi.mocked(api.saveMacro).mockImplementation(async (saved) => ({
      definition: saved,
      state: { state: "stopped", hotkeyError: null }
    }));
    const user = userEvent.setup();
    render(Macro, { locale: "en" });
    await waitFor(() => expect(api.getMacro).toHaveBeenCalled());

    await user.click(screen.getByRole("button", { name: "Record hotkey" }));
    const hotkey = screen.getByLabelText("Hotkey");
    hotkey.focus();
    await user.keyboard("{F7}");
    expect(hotkey).toHaveValue("F7");
    expect(screen.getByRole("button", { name: "Record hotkey" })).toHaveAttribute("aria-pressed", "false");

    await user.type(screen.getByLabelText("Target window (optional)"), "   ");
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(api.saveMacro).toHaveBeenCalledWith({ ...definition, hotkey: "F7", targetWindow: null });
  });
});
