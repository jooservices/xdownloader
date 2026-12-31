export type AddedWithin = "" | "1d" | "7d" | "30d";

export type FilterForm = {
  sites: string[];
  tags: string[];
  sizeFromMb: number | "";
  sizeToMb: number | "";
  addedWithin: AddedWithin;
  missing: boolean;
  duplicate: boolean;
  pin: boolean;
  pinName: string;
};

export const MB = 1_000_000;

export const EMPTY_FILTER: FilterForm = {
  sites: [],
  tags: [],
  sizeFromMb: "",
  sizeToMb: "",
  addedWithin: "",
  missing: false,
  duplicate: false,
  pin: false,
  pinName: "",
};

const WINDOWS = new Set<string>(["1d", "7d", "30d"]);

function addUnique(list: string[], raw: string): void {
  const value = raw.trim();
  if (value !== "" && !list.includes(value)) {
    list.push(value);
  }
}

function bytesToMb(raw: string): number | "" {
  if (!/^\d+$/.test(raw)) {
    return "";
  }
  return Math.round((Number(raw) / MB) * 1000) / 1000;
}

function applyClause(form: FilterForm, part: string): void {
  const split = part.indexOf(":");
  if (split <= 0) {
    return;
  }
  const key = part.slice(0, split);
  const value = part.slice(split + 1);
  const handlers: Record<string, () => void> = {
    site: () => addUnique(form.sites, value),
    tag: () => addUnique(form.tags, value),
    size_from: () => void (form.sizeFromMb = bytesToMb(value)),
    size_to: () => void (form.sizeToMb = bytesToMb(value)),
    added_within: () => void (WINDOWS.has(value) && (form.addedWithin = value as AddedWithin)),
    missing: () => void (value === "true" && (form.missing = true)),
    duplicate: () => void (value === "true" && (form.duplicate = true)),
  };
  handlers[key]?.();
}

/** Reads the ?filter= grammar into the form fields of V14. */
export function parseFilter(raw: string): FilterForm {
  const form: FilterForm = { ...EMPTY_FILTER, sites: [], tags: [] };
  for (const part of raw.split(",")) {
    const trimmed = part.trim();
    if (trimmed !== "") {
      applyClause(form, trimmed);
    }
  }
  return form;
}

function cleaned(values: readonly string[], prefix: string): string[] {
  return values.map((v) => v.trim()).filter((v) => v !== "").map((v) => `${prefix}:${v}`);
}

function sizeClause(prefix: string, mb: number | ""): string[] {
  return mb === "" ? [] : [`${prefix}:${Math.round(mb * MB)}`];
}

/** Builds the comma-separated API filter grammar from the V14 fields. */
export function buildFilter(form: FilterForm, allowTags: boolean): string {
  const parts = [
    ...cleaned(form.sites, "site"),
    ...(allowTags ? cleaned(form.tags, "tag") : []),
    ...sizeClause("size_from", form.sizeFromMb),
    ...sizeClause("size_to", form.sizeToMb),
    ...(form.addedWithin === "" ? [] : [`added_within:${form.addedWithin}`]),
    ...(form.missing ? ["missing:true"] : []),
    ...(form.duplicate ? ["duplicate:true"] : []),
  ];
  return parts.join(",");
}

/** Picks the name to save with POST /saved-filters when pinning to the side list. */
export function defaultFilterName(form: FilterForm, filter: string): string {
  return form.pinName.trim() || form.sites[0] || form.tags[0] || filter;
}

/** Normalizes a Mantine NumberInput value into a non-negative number in MB or empty. */
export function toMbInput(value: number | string): number | "" {
  if (typeof value === "string" && value.trim() === "") {
    return "";
  }
  const num = Number(value);
  return Number.isFinite(num) && num >= 0 ? num : "";
}
