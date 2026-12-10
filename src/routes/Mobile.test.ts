import { render, screen, waitFor } from "@testing-library/svelte";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../lib/api";
import { mobile } from "../lib/stores/runtime";
import Mobile from "./Mobile.svelte";

vi.mock("../lib/api", { spy: true });

const available: api.MobileView = {
  available: true,
  error: null,
  port: 47800,
  interactive: false,
  authenticated: 1,
  webrtcOpen: 1,
  lastWebrtcError: null,
  devices: [
    { id: "phone-1", pushEnabled: true },
    { id: "phone-2", pushEnabled: false }
  ]
};

describe("Mobile", () => {
  beforeEach(() => {
    mobile.set(available);
  });

  it("pairs with a QR drawn on the desktop and shows no stream of the captcha", async () => {
    vi.mocked(api.createPairingOffer).mockResolvedValue({
      payload: '{"v":1,"host":"192.0.2.10","port":47800,"code":"pairing-code"}',
      url: "ws://192.0.2.10:47800",
      expiresAt: 1_900_000_000
    });
    const user = userEvent.setup();
    const { container } = render(Mobile, { locale: "en" });

    await user.click(screen.getByRole("button", { name: "Show QR" }));
    expect(await screen.findByRole("img", { name: "Phone pairing QR code" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "New QR" })).toBeInTheDocument();
    expect(container.querySelector("img, canvas, video, picture")).toBeNull();
    expect(await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).toHaveProperty("violations", []);
  });

  it("revokes the device that was chosen", async () => {
    vi.mocked(api.revokeDevice).mockResolvedValue({ ...available, devices: [available.devices[0]] });
    const user = userEvent.setup();
    render(Mobile, { locale: "en" });

    await user.click(screen.getByRole("button", { name: "Revoke phone-2" }));
    expect(api.revokeDevice).toHaveBeenCalledWith("phone-2");
  });

  it("allows typing from the phone only once Rust reports it", async () => {
    vi.mocked(api.setInteractive).mockResolvedValue({ ...available, interactive: true });
    const user = userEvent.setup();
    render(Mobile, { locale: "en" });

    const typing = screen.getByRole("checkbox", { name: "Allow typing from the phone" });
    await user.click(typing);
    expect(api.setInteractive).toHaveBeenCalledWith(true);
    await waitFor(() => expect(typing).toBeEnabled());
    expect(typing).not.toBeChecked();

    mobile.set({ ...available, interactive: true });
    await waitFor(() => expect(typing).toBeChecked());
  });

  it("explains why pairing is unavailable and disables typing", () => {
    mobile.set({ ...available, available: false, error: "port 47800 in use", devices: [] });
    render(Mobile, { locale: "en" });

    expect(screen.getByRole("alert")).toHaveTextContent("port 47800 in use");
    expect(screen.getByRole("checkbox", { name: "Allow typing from the phone" })).toBeDisabled();
  });
});
