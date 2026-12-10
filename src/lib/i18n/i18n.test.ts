import { describe, expect, it } from "vitest";
import { en, ptBR, t, type MessageKey } from "./index";

describe("i18n", () => {
  it("keeps Portuguese and English catalogs in sync", () => {
    expect(Object.keys(en).sort()).toEqual(Object.keys(ptBR).sort());
  });

  it("uses Brazilian Portuguese for missing translations and unknown system locales", () => {
    const key = Object.keys(ptBR)[0] as MessageKey;
    expect(t(key, "en")).toBe(en[key]);
    expect(t(key, "pt-BR")).toBe(ptBR[key]);
    expect(t(key, "fr-FR")).toBe(ptBR[key]);
  });
});
