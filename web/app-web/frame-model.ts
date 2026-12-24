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
