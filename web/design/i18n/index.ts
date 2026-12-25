import { createContext, createElement, useContext, type ReactNode } from "react";
import en from "./en.json" with { type: "json" };
import vi from "./vi.json" with { type: "json" };

export type Key = keyof typeof import("./vi.json");
export type Values = Record<string, string | number>;
export type Language = "vi" | "en";
export type SpeedUnit = "MB/s" | "Mbit/s";

const TABLES: Record<Language, Record<string, string>> = { vi, en };
const LOCALES: Record<Language, string> = { vi: "vi-VN", en: "en-US" };
const LanguageContext = createContext<Language>("vi");

export function LanguageProvider(props: { language: Language; children?: ReactNode }) {
  return createElement(LanguageContext.Provider, { value: props.language }, props.children);
}

function pick(
  table: Readonly<Record<string, string>>,
  key: string,
  values: Values,
  language: Language,
): string {
  const rule =
    typeof values.count === "number"
      ? new Intl.PluralRules(LOCALES[language]).select(values.count)
      : "";
  return table[`${key}.${rule}`] ?? table[`${key}.other`] ?? table[key] ?? key;
}

export function translate(
  table: Readonly<Record<string, string>>,
  key: string,
  values: Values = {},
  language: Language = "vi",
): string {
  return pick(table, key, values, language).replace(/\{(\w+)\}/g, (hole, name: string) =>
    name in values ? String(values[name]) : hole,
  );
}

export function useLanguage(): Language {
  return useContext(LanguageContext);
}

export function useText(): (key: Key, values?: Values) => string {
  const language = useContext(LanguageContext);
  return (key, values) => translate(TABLES[language], key, values, language);
}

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
