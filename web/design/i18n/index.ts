import { createContext, createElement, useContext, type ReactNode } from "react";
import en from "./en.json" with { type: "json" };
import vi from "./vi.json" with { type: "json" };

export type Key = keyof typeof import("./vi.json");
export type Values = Record<string, string | number>;
export type Language = "vi" | "en";
export type SpeedUnit = "MB/s" | "Mbit/s";

const TABLES: Record<Language, Record<Key, string>> = { vi, en };
const LanguageContext = createContext<Language>("vi");

export function LanguageProvider(props: { language: Language; children?: ReactNode }) {
  return createElement(LanguageContext.Provider, { value: props.language }, props.children);
}

export function translate<K extends string>(
  table: Readonly<Record<K, string>>,
  key: K,
  values: Values = {},
): string {
  return table[key].replace(/\{(\w+)\}/g, (hole, name: string) =>
    name in values ? String(values[name]) : hole,
  );
}

export function useLanguage(): Language {
  return useContext(LanguageContext);
}

export function useText(): (key: Key, values?: Values) => string {
  const table = TABLES[useContext(LanguageContext)];
  return (key, values) => translate(table, key, values);
}

const LOCALES: Record<Language, string> = { vi: "vi-VN", en: "en-US" };

function megabytes(value: number, lang: Language, digits: number): string {
  return new Intl.NumberFormat(LOCALES[lang], {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
    useGrouping: true,
  }).format(value);
}

// 1 MB = 1,000,000 bytes. From 1000 MB on, no decimal part.
export function bytes(n: number, lang: Language): string {
  const mb = n / 1_000_000;
  return `${megabytes(mb, lang, mb >= 1000 ? 0 : 1)} MB`;
}

export function speed(bytesPerSec: number, unit: SpeedUnit, lang: Language): string {
  const factor = unit === "MB/s" ? 1 : 8;
  return `${megabytes((bytesPerSec * factor) / 1_000_000, lang, 1)} ${unit}`;
}
