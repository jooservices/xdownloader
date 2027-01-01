import { siteOf, type PolicyStorageArea } from "./policy.ts";

/** Two cancels on one site within this time make the popup offer to skip the site (V69). */
export const WINDOW_MS = 10 * 60_000;
export const CANCELS_KEY = "site_cancels";
export const REFUSED_KEY = "site_cancels_refused";
const CANCELS_MAX = 50;
const OWN_MAX = 200;

export interface Cancel {
  site: string;
  at: number;
}

export type CancelArea = Pick<PolicyStorageArea, "get" | "set">;

/** True when the site has two cancels in the last 10 minutes and the user has not said no before. */
export function shouldOffer(cancels: { site: string; at: number }[], site: string, refused: string[], now: number): boolean {
  const host = siteOf(site);
  if (host === "" || refused.some((entry) => siteOf(entry) === host)) return false;
  const recent = cancels.filter((row) => siteOf(row.site) === host && row.at <= now && now - row.at <= WINDOW_MS);
  return recent.length >= 2;
}

function isCancel(value: unknown): value is Cancel {
  if (typeof value !== "object" || value === null) return false;
  const row = value as Record<string, unknown>;
  return typeof row.site === "string" && typeof row.at === "number";
}

async function readList(area: CancelArea | undefined, key: string): Promise<unknown[]> {
  if (area === undefined) return [];
  try {
    const raw = (await area.get(key))[key];
    return Array.isArray(raw) ? raw : [];
  } catch {
    return [];
  }
}

export async function readCancels(area: CancelArea | undefined): Promise<Cancel[]> {
  return (await readList(area, CANCELS_KEY)).filter(isCancel);
}

export async function readRefused(area: CancelArea | undefined): Promise<string[]> {
  return (await readList(area, REFUSED_KEY)).filter((row): row is string => typeof row === "string");
}

/** Remembers one cancel for the site of `link`; old ones are dropped. Never throws. */
export async function recordCancel(area: CancelArea | undefined, link: string, now: number): Promise<void> {
  const site = link.includes("://") ? siteOf(link) : "";
  if (area === undefined || site === "") return;
  try {
    const kept = (await readCancels(area)).filter((row) => now - row.at <= WINDOW_MS);
    await area.set({ [CANCELS_KEY]: [...kept, { site, at: now }].slice(-CANCELS_MAX) });
  } catch {
    // A full store must not disturb a download.
  }
}

/** Remembers a no, so the offer for this site never comes again. Never throws. */
export async function refuseSite(area: CancelArea | undefined, site: string): Promise<void> {
  const host = siteOf(site);
  if (area === undefined || host === "") return;
  try {
    const refused = await readRefused(area);
    if (refused.some((entry) => siteOf(entry) === host)) return;
    await area.set({ [REFUSED_KEY]: [...refused, host] });
  } catch {
    // The offer may come once more.
  }
}

const own = new Set<number>();

/** The extension cancels the browser copy itself after a handoff; that is not a user cancel. */
export function markOwnCancel(id: number): void {
  own.add(id);
  if (own.size > OWN_MAX) own.delete(own.values().next().value as number);
}

export function isOwnCancel(id: number): boolean {
  return own.has(id);
}

interface CancelDelta {
  id: number;
  error?: { current?: string };
}

export interface CancelWatch {
  downloads: {
    onChanged: { addListener(listener: (delta: CancelDelta) => void): void };
    search(query: { id: number }): Promise<{ url?: string; finalUrl?: string }[]>;
  };
  area(): CancelArea | undefined;
  ours(id: number): boolean;
  now(): number;
}

/** Counts a download the user cancelled in the browser (its save dialog or its list). */
export function watchUserCancels(tools: CancelWatch): void {
  tools.downloads.onChanged.addListener((delta) => {
    if (delta.error?.current !== "USER_CANCELED" || tools.ours(delta.id)) return;
    void tools.downloads.search({ id: delta.id }).then(
      (found) => recordCancel(tools.area(), found[0]?.finalUrl || found[0]?.url || "", tools.now()),
      () => undefined,
    );
  });
}
