import { render, screen } from "@testing-library/svelte";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../lib/api";
import { audioError, detector, health, lastCaptcha, macroState, mobile } from "../lib/stores/runtime";
import Home from "./Home.svelte";

vi.mock("../lib/api", { spy: true });

describe("Home", () => {
  beforeEach(() => {
    detector.set({ running: true, captchaPresent: true, sessionId: 7, lastError: null, monitorFallback: false });
    lastCaptcha.set({ kind: "appeared", sessionId: 7, occurredAtMs: 1_000, expiresAtMs: 61_000 });
    macroState.set({ state: "paused", hotkeyError: null });
    mobile.set({
      available: true,
      error: null,
      port: 47800,
      interactive: false,
      authenticated: 1,
      webrtcOpen: 1,
      lastWebrtcError: null,
      devices: [{ id: "phone-1", pushEnabled: true }]
    });
    health.set([{ channel: "telegram", status: "degraded", message: "retrying", droppedAlerts: 0 }]);
    audioError.set(null);
  });

  it("reports a captcha on screen without ever showing the picture", async () => {
    const { container } = render(Home, { locale: "en" });

    expect(screen.getByText("On screen")).toBeInTheDocument();
    expect(screen.getByText("Paused")).toBeInTheDocument();
    expect(screen.getByText("Degraded")).toBeInTheDocument();
    expect(container.querySelector("img, canvas, video, picture")).toBeNull();
    expect(await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).toHaveProperty("violations", []);
  });

  it("keeps monitoring as reported when stopping fails, with the error next to the button", async () => {
    vi.mocked(api.stopDetector).mockRejectedValue(new Error("capture thread busy"));
    const user = userEvent.setup();
    render(Home, { locale: "en" });

    await user.click(screen.getByRole("button", { name: "Stop monitoring" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("capture thread busy");
    expect(screen.getByRole("button", { name: "Stop monitoring" })).toBeEnabled();
    expect(screen.getByText("Active")).toBeInTheDocument();
  });

  it("shows why the phone server is not running", () => {
    mobile.set({
      available: false,
      error: "port 47800 in use",
      port: null,
      interactive: false,
      authenticated: 0,
      webrtcOpen: 0,
      lastWebrtcError: null,
      devices: []
    });
    render(Home, { locale: "en" });

    expect(screen.getByText("port 47800 in use")).toBeInTheDocument();
  });
});
