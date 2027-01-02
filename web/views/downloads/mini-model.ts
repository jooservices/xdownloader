import { isLink } from "../add/add-model.ts";

export const MINI_ROWS = 3;
/** The size of the floating window, in css pixels. */
export const MINI_SIZE = { width: 340, height: 460 };

type Clip = { getData(type: string): string };
type Sheets = { documentElement: { attributes: ArrayLike<{ name: string; value: string }> }; styleSheets: ArrayLike<{ href: string | null; cssRules: ArrayLike<{ cssText: string }> }> };

/** The links in a dropped or pasted text, each once, in the order they were written. */
export function linksOf(text: string): string[] {
  return [...new Set(text.split(/\s+/).filter((part) => isLink(part)))];
}

/** What a drop carries: a list of addresses when the browser gives one, else plain text. */
export function dropText(data: Clip): string {
  return data.getData("text/uri-list") || data.getData("text/plain");
}

/** The add dialog of the app for these links: one link goes to V22, several to V23. */
export function addAddress(links: string[]): string {
  return links.length === 1 ? `/downloads/add?link=${encodeURIComponent(links[0] as string)}` : `/downloads/add/many?link=${encodeURIComponent(links.join("\n"))}`;
}

/** Whole percent, never above 100; null when the size is not known. */
export function percentOf(done: number, size: number | null): number | null {
  return size === null || size <= 0 ? null : Math.min(100, Math.floor((done / size) * 100));
}

/** What the page has: the look of the app for the new window. Style sheets with an address are linked, the others are copied. */
export function lookOf(from: Sheets): { attributes: { name: string; value: string }[]; links: string[]; styles: string[] } {
  const sheets = Array.from(from.styleSheets);
  return {
    attributes: Array.from(from.documentElement.attributes, ({ name, value }) => ({ name, value })),
    links: sheets.flatMap((sheet) => (sheet.href === null ? [] : [sheet.href])),
    styles: sheets.filter((sheet) => sheet.href === null).map((sheet) => Array.from(sheet.cssRules, (rule) => rule.cssText).join("\n")),
  };
}
