import { render, screen } from "@testing-library/svelte";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { describe, expect, it, vi } from "vitest";
import AppShell from "./AppShell.svelte";

describe("AppShell", () => {
  it("exposes one main landmark and an accessible navigation", async () => {
    const { container } = render(AppShell, { route: "home", locale: "pt-BR" });
    expect(screen.getAllByRole("main")).toHaveLength(1);
    expect(screen.getByRole("navigation", { name: /navegação principal/i })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1 })).toBeInTheDocument();
    expect(await axe.run(container, { rules: { "color-contrast": { enabled: false } } })).toHaveProperty("violations", []);
  });

  it("navigates with native keyboard controls and marks the current route", async () => {
    const onNavigate = vi.fn();
    const user = userEvent.setup();
    render(AppShell, { route: "home", locale: "en", onNavigate });

    const macro = screen.getByRole("button", { name: /^macro$/i });
    await user.tab();
    expect(screen.getByRole("button", { name: /home/i })).toHaveFocus();
    await user.tab();
    expect(macro).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(onNavigate).toHaveBeenCalledWith("macro");
    expect(screen.getByRole("button", { name: /home/i })).toHaveAttribute("aria-current", "page");
  });
});
