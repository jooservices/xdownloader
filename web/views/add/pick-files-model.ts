export type FileChoice = {
  name: string;
  kind: "file" | "image" | "media" | "page";
  fits: boolean;
  checksum: boolean;
};

export type KindFilter = "all" | FileChoice["kind"];

function escapeRegex(text: string): string {
  return text.replace(/[|\\{}()[\]^$+?.]/g, "\\$&");
}

function globRegex(pattern: string): RegExp {
  const source = [...pattern].map((character) => {
    if (character === "*") return ".*";
    if (character === "?") return ".";
    return escapeRegex(character);
  }).join("");
  return new RegExp(`^${source}$`, "iu");
}

/** Plain text searches anywhere in a name; wildcards match the whole name. */
export function matchesName(name: string, query: string): boolean {
  const text = query.trim();
  if (text === "") return true;
  if (text.includes("*") || text.includes("?")) return globRegex(text).test(name);
  return name.toLocaleLowerCase().includes(text.toLocaleLowerCase());
}

/** The shown rows for a name pattern and an optional kind. */
export function visibleFiles(items: readonly FileChoice[], query: string, kind: KindFilter): number[] {
  return items.flatMap((item, index) => (kind !== "all" && item.kind !== kind) || !matchesName(item.name, query) ? [] : [index]);
}

/** A computer match and its checksum start selected, or all items when there is no match. */
export function initiallySelected(items: readonly FileChoice[]): number[] {
  if (!items.some((item) => item.fits)) return items.map((_, index) => index);
  return items.flatMap((item, index) => (item.fits || item.checksum ? [index] : []));
}

/** Same-origin engine preview route for an image entry of a resolution. */
export function previewUrl(resolutionId: string, entryIndex: number): string {
  return `/api/v1/resolutions/${encodeURIComponent(resolutionId)}/entries/${entryIndex}/preview`;
}
