import { render, screen, waitFor } from "@testing-library/svelte";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../lib/api";
import { health, whatsappEvent } from "../lib/stores/runtime";
import Notifications from "./Notifications.svelte";

vi.mock("../lib/api", { spy: true });

const TOPIC = "neha-0123456789abcdef0123456789abcdef";
const SUBSCRIBE_URL = `ntfy://ntfy.example/${TOPIC}`;

function view(overrides: Partial<api.NotificationsView> = {}): api.NotificationsView {
  return {
    phonePush: { enabled: true, server: "https://ntfy.example", phonesWithAlerts: 1 },
    channels: [{ id: "c1", name: "Raid", server: "https://ntfy.example", enabled: true, maskedTopic: "neha-…cdef" }],
    channelsError: null,
    telegram: { enabled: false, chatIdMasked: null, tokenSaved: false },
    whatsapp: { available: true, enabled: false, recipientMasked: null },
    ...overrides
  };
}

describe("Notifications", () => {
  beforeEach(() => {
    vi.mocked(api.getNotifications).mockResolvedValue(view());
    vi.mocked(api.ntfySubscribeUrl).mockResolvedValue(SUBSCRIBE_URL);
    health.set([{ channel: "ntfy-channels", status: "ok", message: null, droppedAlerts: 0 }]);
    whatsappEvent.set(null);
  });

  it("shows ntfy topics masked and hands out the full link only as a QR", async () => {
    const user = userEvent.setup();
    const { container } = render(Notifications, { locale: "en" });

    expect(await screen.findByText(/neha-…cdef/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Show QR" }));

    expect(api.ntfySubscribeUrl).toHaveBeenCalledWith("c1");
    expect(await screen.findByRole("img", { name: "ntfy subscription QR code" })).toBeInTheDocument();
    expect(container.textContent).not.toContain(TOPIC);
    expect(await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).toHaveProperty("violations", []);
  });

  it("copies the subscribe link and confirms it", async () => {
    const user = userEvent.setup();
    render(Notifications, { locale: "en" });

    await user.click(await screen.findByRole("button", { name: "Copy link" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Link copied");
    expect(await navigator.clipboard.readText()).toBe(SUBSCRIBE_URL);
  });

  it("hides the old QR once the topic is rotated", async () => {
    vi.mocked(api.rotateNtfyChannel).mockResolvedValue(view());
    const user = userEvent.setup();
    render(Notifications, { locale: "en" });

    await user.click(await screen.findByRole("button", { name: "Show QR" }));
    await screen.findByRole("img", { name: "ntfy subscription QR code" });
    await user.click(screen.getByRole("button", { name: "Rotate topic" }));

    expect(api.rotateNtfyChannel).toHaveBeenCalledWith("c1");
    await waitFor(() => expect(screen.queryByRole("img", { name: "ntfy subscription QR code" })).toBeNull());
  });

  it("treats the Telegram token as write-only", async () => {
    vi.mocked(api.setTelegramToken).mockResolvedValue(
      view({ telegram: { enabled: false, chatIdMasked: null, tokenSaved: true } })
    );
    const user = userEvent.setup();
    const { container } = render(Notifications, { locale: "en" });

    const token = await screen.findByLabelText(/Bot token/);
    expect(token).toHaveAttribute("type", "password");
    expect(screen.getByText(/Bot token — not saved/)).toBeInTheDocument();
    await user.type(token, "123456:secret-token");
    await user.click(token.closest("form")!.querySelector("button[type=submit]")!);

    expect(api.setTelegramToken).toHaveBeenCalledWith("123456:secret-token");
    expect(await screen.findByText(/Bot token — saved/)).toBeInTheDocument();
    expect(token).toHaveValue("");
    expect(container.innerHTML).not.toContain("secret-token");
  });

  it("shows a failed channel test next to that channel", async () => {
    vi.mocked(api.testChannel).mockRejectedValue("ntfy answered 429");
    const user = userEvent.setup();
    render(Notifications, { locale: "en" });

    const section = (await screen.findByRole("heading", { name: "Desktop ntfy channels" })).closest("section")!;
    const test = Array.from(section.querySelectorAll("button")).find((button) => button.textContent === "Test")!;
    await user.click(test);

    expect(api.testChannel).toHaveBeenCalledWith("ntfy-channels");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("ntfy answered 429");
    expect(section).toContainElement(alert);
  });
});
