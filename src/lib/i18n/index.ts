import { en } from "./en";
import { ptBR } from "./pt-BR";

export { en, ptBR };
export type Locale = "pt-BR" | "en";
export type MessageKey = keyof typeof ptBR;

const catalogs: Record<Locale, Record<MessageKey, string>> = {
  "pt-BR": ptBR,
  en
};

export function resolveLocale(systemLocale?: string | null): Locale {
  return systemLocale?.toLowerCase().startsWith("en") ? "en" : "pt-BR";
}

export function t(key: MessageKey, locale: Locale): string;
export function t(key: MessageKey, locale: string): string;
export function t(key: MessageKey, locale: string): string {
  const catalog = Object.hasOwn(catalogs, locale) ? catalogs[locale as Locale] : ptBR;
  return catalog[key] ?? ptBR[key];
}
