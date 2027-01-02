import type { Download } from "@xdownloader/data";

export type Check = "checked" | "wrong" | "unchecked";
export type Offer = { file: boolean; folder: boolean; why: "infected" | "gone" | null };

const FINISHED = "/downloads/finished";

/** The address of V27 for the downloads that have just finished. */
export function finishedAddress(ids: string[]): string {
  return `${FINISHED}?ids=${ids.map(encodeURIComponent).join(",")}`;
}

/** Whether the content was checked against its checksum, and how it came out. */
export function checkOf(item: Download): Check {
  if (item.verified === "matched") {
    return "checked";
  }
  return item.verified === "mismatched" ? "wrong" : "unchecked";
}

/** What may be opened: a missing file opens nothing, an infected one only shows its folder. */
export function offerOf(item: Download): Offer {
  if (item.presence !== "here") {
    return { file: false, folder: false, why: "gone" };
  }
  return item.scan === "infected" ? { file: false, folder: true, why: "infected" } : { file: true, folder: true, why: null };
}
