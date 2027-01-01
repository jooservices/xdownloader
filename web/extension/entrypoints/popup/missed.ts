import { readEngineOffMisses, type CaptureMiss, type PolicyStorageArea } from "../../capture/policy.ts";

export type MissedSessionStore = Pick<PolicyStorageArea, "get">;

/** Combines session `engine_off` rows first, followed by missed rows from the engine. */
export function mergeMissed(engineOff: CaptureMiss[], fromEngine: CaptureMiss[]): CaptureMiss[] {
  return [...engineOff, ...fromEngine];
}

/** Renders missed captures in the popup, always showing `engine_off` rows first. */
export async function showMissed(
  session: MissedSessionStore | undefined,
  fetchEngine: () => Promise<CaptureMiss[]>,
  list: HTMLUListElement,
): Promise<void> {
  const engineOff = await readEngineOffMisses(session);
  const engineRows = await fetchEngine().catch(() => [] as CaptureMiss[]);
  const rows = mergeMissed(engineOff, engineRows);
  list.replaceChildren();
  list.hidden = rows.length === 0;
  for (const row of rows) {
    const item = list.ownerDocument.createElement("li");
    item.textContent = `${row.name === "" ? row.link : row.name} — ${row.reason}`;
    list.append(item);
  }
}
