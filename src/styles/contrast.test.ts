import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

function luminance(hex: string): number {
  const channels = hex.match(/[a-f\d]{2}/gi)?.map((value) => parseInt(value, 16) / 255) ?? [];
  const [red, green, blue] = channels.map((value) => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4);
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

function contrast(left: string, right: string): number {
  const [light, dark] = [luminance(left), luminance(right)].sort((a, b) => b - a);
  return (light + 0.05) / (dark + 0.05);
}

describe("color tokens", () => {
  it("keeps body text and focus indicators above their minimum contrast", () => {
    const css = readFileSync(resolve(process.cwd(), "src/styles/tokens.css"), "utf8");
    const token = (name: string) => {
      const value = css.match(new RegExp(`--${name}:\\s*(#[a-f\\d]{6})`, "i"))?.[1];
      if (!value) throw new Error(`Missing token ${name}`);
      return value;
    };

    expect(contrast(token("foreground"), token("background"))).toBeGreaterThanOrEqual(4.5);
    expect(contrast(token("muted-foreground"), token("card"))).toBeGreaterThanOrEqual(4.5);
    expect(contrast(token("focus"), token("background"))).toBeGreaterThanOrEqual(3);
  });
});
