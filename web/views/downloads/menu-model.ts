import type { RowAction } from "@xdownloader/blocks/types.ts";
import type { Outcome, Saved } from "@xdownloader/data";

// The order of the picture: this file, then the download, then the queues, then remove.
export const GROUPS: RowAction[][] = [
  ["verify", "open", "open_folder", "download_here", "details", "urgent", "settings", "pause", "resume"],
  ["copy_link", "open_page", "again", "move", "send"],
  ["queue"],
  ["remove"],
];

/** The groups that have an action to show, in the order of the picture. */
export function groupsOf(shown: readonly RowAction[], hasQueues: boolean): RowAction[][] {
  const wanted = new Set(shown.filter((action) => action !== "queue" || hasQueues));
  return GROUPS.map((group) => group.filter((action) => wanted.has(action))).filter((group) => group.length > 0);
}

/** A saved change is done; a conflict says the download changed meanwhile. */
export function outcomeOf(saved: Saved): Outcome {
  if (saved.kind === "saved") {
    return { kind: "done" };
  }
  return { kind: "failed", code: saved.kind === "conflict" ? "revision.old" : saved.code };
}
