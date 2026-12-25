import type { Key } from "@xdownloader/design/i18n";
import type { SettingsPage, SettingsRow } from "./types.ts";

export type Hit = { page: SettingsPage; row: SettingsRow | null };
export type Say = (key: Key) => string;

/** Lower case without accents, so that "ket noi" finds "Kết nối" and "dang" finds "đang". */
export function fold(text: string): string {
  return text.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "").replaceAll("đ", "d");
}

/** The rows whose label or hint holds the words; a page with no such row is found by its title and its words. */
export function search(pages: readonly SettingsPage[], query: string, say: Say): Hit[] {
  const needle = fold(query.trim());
  const has = (keys: (Key | undefined)[]) => keys.some((key) => key !== undefined && fold(say(key)).includes(needle));
  return pages.flatMap((page): Hit[] => {
    const rows = page.groups.flatMap((group) => group.rows).filter((row) => has([row.label, row.hint]));
    if (rows.length > 0) {
      return rows.map((row) => ({ page, row }));
    }
    return has([page.title, ...page.words]) ? [{ page, row: null }] : [];
  });
}

/** The page of an address; an unknown or missing name opens the first page. */
export function pageOf(pages: readonly SettingsPage[], id: string | undefined): SettingsPage {
  return pages.find((page) => page.id === id) ?? (pages[0] as SettingsPage);
}
