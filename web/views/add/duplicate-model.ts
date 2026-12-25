import type { Language } from "@xdownloader/design/i18n";

export type Way = "open" | "replace" | "rename";

const KEY = "xd.duplicate.way";
const WAYS: readonly Way[] = ["open", "replace", "rename"];
const DATE: Record<Language, [string, "numeric" | "short"]> = { vi: ["vi-VN", "numeric"], en: ["en-GB", "short"] };

/** The ways this engine offers; opening needs the content of the earlier file. */
export const waysOf = (canOpen: boolean): Way[] => (canOpen ? [...WAYS] : WAYS.filter((way) => way !== "open"));

/** The picked way when it is offered, else the first one: opening is the default. */
export const pickWay = (ways: Way[], picked: Way): Way => (ways.includes(picked) ? picked : (ways[0] as Way));

/** "vlc.exe" becomes "vlc (2).exe"; a name without an extension gets the number at its end. */
export const copyName = (name: string): string => name.replace(/(\.[^./]+)?$/, " (2)$1");

export function dateText(iso: string, language: Language): string {
  const [locale, month] = DATE[language];
  return new Intl.DateTimeFormat(locale, { day: "numeric", month }).format(new Date(iso));
}

/** The choice kept for this batch of duplicates (this browser tab only). */
export function recall(): Way | undefined {
  const kept = globalThis.sessionStorage.getItem(KEY);
  return WAYS.find((way) => way === kept);
}

export function remember(way: Way | undefined): void {
  if (way === undefined) {
    globalThis.sessionStorage.removeItem(KEY);
  } else {
    globalThis.sessionStorage.setItem(KEY, way);
  }
}
