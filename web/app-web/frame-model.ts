import type { Key } from "@xdownloader/design/i18n";
import type { Place, Status } from "@xdownloader/blocks/SideList.tsx";
import type { Capabilities } from "@xdownloader/data";
import type { PageEntry, Role } from "./pages.ts";

const LIST = "/downloads";
const STATUSES: readonly Status[] = ["all", "running", "queued", "paused", "completed", "attention"];
const RANK: Record<Role, number> = { viewer: 0, member: 1, admin: 2 };

function allowed(entry: PageEntry, caps: Capabilities | undefined): boolean {
  if (entry.capability !== undefined && !caps?.capabilities.includes(entry.capability)) {
    return false;
  }
  return entry.role === undefined || (caps !== undefined && RANK[caps.user.role] >= RANK[entry.role]);
}

/** The pages the side list may show: the engine can do it, the user may see it, and the mode asks for it. */
export function visiblePages(pages: readonly PageEntry[], caps: Capabilities | undefined, mode: "simple" | "full"): PageEntry[] {
  return pages.filter((entry) => (mode === "full" || !entry.advanced) && allowed(entry, caps));
}

/** Which entry of the side list is open at this address. */
export function placeOf(pathname: string, search: string, pages: readonly PageEntry[]): Place | undefined {
  if (pathname === LIST) {
    const query = new URLSearchParams(search);
    const filter = query.get("filter");
    const state = STATUSES.find((s) => s === query.get("state"));
    return filter === null ? { group: "status", id: state ?? "all" } : { group: "filter", id: filter };
  }
  const page = pages.find((entry) => pathname === entry.path || pathname.startsWith(`${entry.path}/`));
  return page === undefined ? undefined : { group: "page", id: page.id };
}

export function addressOf(place: Place, pages: readonly PageEntry[]): string {
  if (place.group === "status") {
    return place.id === "all" ? LIST : `${LIST}?state=${place.id}`;
  }
  if (place.group === "filter") {
    return `${LIST}?filter=${encodeURIComponent(place.id)}`;
  }
  return pages.find((entry) => entry.id === place.id)?.path ?? LIST;
}

export type TabId = "downloads" | "schedule" | "add" | "devices" | "settings";

/** The places of the bar of a phone, in the order of the picture. */
export const TABS: readonly { id: TabId; to: string }[] = [
  { id: "downloads", to: LIST },
  { id: "schedule", to: "/schedule" },
  { id: "add", to: `${LIST}/add` },
  { id: "devices", to: "/devices" },
  { id: "settings", to: "/settings/general" },
];

/** Which place of the bar is open at this address. */
export function tabOf(pathname: string): TabId | undefined {
  const exact = TABS.find((tab) => tab.to === pathname);
  if (exact !== undefined) {
    return exact.id;
  }
  if (pathname.startsWith(`${LIST}/`)) {
    return "downloads";
  }
  return pathname.startsWith("/settings/") ? "settings" : undefined;
}

const STATUS_NAMES: Record<Status, Key> = {
  all: "side.all",
  running: "state.running",
  queued: "state.queued",
  paused: "state.paused",
  completed: "state.completed",
  attention: "side.attention",
};

/** What the command palette may go to: the status entries and the pages of the side list, as the side list shows them. */
export function placesFor(
  pages: readonly PageEntry[],
  caps: Capabilities | undefined,
  mode: "simple" | "full",
  say: (key: Key) => string,
): { id: string; label: string; to: string }[] {
  const statuses = STATUSES.map((id) => ({ id: `status:${id}`, label: say(STATUS_NAMES[id]), to: addressOf({ group: "status", id }, pages) }));
  const others = visiblePages(pages, caps, mode).map((entry) => ({ id: entry.id, label: say(entry.title), to: entry.path }));
  return [...statuses, ...others];
}
