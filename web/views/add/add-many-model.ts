export type BatchLink = { url: string; line: number };
export type ParsedBatch = { links: BatchLink[]; invalid: number[]; duplicates: number[]; tooMany: boolean };

type NumberRange = { values: string[] };
type PatternParts = { text: string[]; ranges: NumberRange[] };

const LIMIT = 10_000;
const SCHEMES = new Set(["http:", "https:", "ftp:", "sftp:", "magnet:"]);

function validLink(text: string): boolean {
  try {
    const parsed = new URL(text);
    return SCHEMES.has(parsed.protocol) && (parsed.protocol === "magnet:" || parsed.hostname !== "");
  } catch {
    return false;
  }
}

function numberValues(start: string, end: string): string[] | undefined {
  if (!/^\d+$/.test(start) || !/^\d+$/.test(end) || Number(start) > Number(end)) return undefined;
  const first = Number(start);
  const last = Number(end);
  if (last - first + 1 > LIMIT) return [];
  const width = Math.max(start.length, end.length);
  return Array.from({ length: last - first + 1 }, (_, index) => String(first + index).padStart(width, "0"));
}

function letterValues(start: string, end: string): string[] | undefined {
  if (!/^[a-z]$/i.test(start) || !/^[a-z]$/i.test(end)) return undefined;
  if ((start === start.toLowerCase()) !== (end === end.toLowerCase())) return undefined;
  const first = start.charCodeAt(0);
  const last = end.charCodeAt(0);
  if (first > last) return undefined;
  return Array.from({ length: last - first + 1 }, (_, index) => String.fromCharCode(first + index));
}

function rangeValues(text: string): string[] | null | undefined {
  if (!text.includes("-")) return undefined;
  const parts = text.split("-");
  if (parts.length !== 2) return null;
  const start = parts[0] as string;
  const end = parts[1] as string;
  const numbers = numberValues(start, end);
  if (numbers !== undefined) return numbers;
  const letters = letterValues(start, end);
  return letters ?? null;
}

function patternParts(text: string): PatternParts | null {
  const parts: PatternParts = { text: [], ranges: [] };
  const brackets = /\[([^\]]*)\]/g;
  let after = 0;
  for (const match of text.matchAll(brackets)) {
    const full = match[0];
    const inner = full.slice(1, -1);
    const values = rangeValues(inner);
    if (values === null) return null;
    if (values === undefined) continue;
    const start = text.indexOf(full, after);
    parts.text.push(text.slice(after, start));
    parts.ranges.push({ values });
    after = start + full.length;
  }
  if (parts.ranges.length === 0) return null;
  parts.text.push(text.slice(after));
  return parts;
}

function expandPattern(text: string): { links: string[]; tooMany: boolean } {
  const parts = patternParts(text);
  if (parts === null) return { links: [text], tooMany: false };
  if (parts.ranges.some((range) => range.values.length === 0)) return { links: [], tooMany: true };
  let links = [parts.text[0] as string];
  for (const [index, range] of parts.ranges.entries()) {
    const tail = parts.text[index + 1] as string;
    const count = links.length * range.values.length;
    if (count > LIMIT) return { links: [], tooMany: true };
    links = links.flatMap((prefix) => range.values.map((value) => `${prefix}${value}${tail}`));
  }
  return { links, tooMany: false };
}

function canonical(text: string): string {
  return new URL(text).href;
}

function lineLinks(text: string, line: number, known: Set<string>, answer: ParsedBatch): void {
  const expanded = expandPattern(text);
  if (expanded.tooMany) {
    answer.tooMany = true;
    answer.invalid.push(line);
    return;
  }
  let invalid = false;
  let duplicate = false;
  for (const url of expanded.links) {
    if (!validLink(url)) {
      invalid = true;
      continue;
    }
    const key = canonical(url);
    if (known.has(key)) {
      duplicate = true;
      continue;
    }
    known.add(key);
    answer.links.push({ url, line });
  }
  if (invalid) answer.invalid.push(line);
  if (duplicate) answer.duplicates.push(line);
}

/** Parses the browser list and expands the same numeric and letter ranges as the engine. */
export function parseBatchText(source: string): ParsedBatch {
  const answer: ParsedBatch = { links: [], invalid: [], duplicates: [], tooMany: false };
  const known = new Set<string>();
  const lines = source.replace(/^\uFEFF/, "").split(/\r\n?|\n/);
  lines.forEach((raw, index) => {
    const text = raw.trim();
    if (text === "" || text.startsWith("#")) return;
    if (/\s|[\u0000-\u001F\u007F]/u.test(text)) {
      answer.invalid.push(index + 1);
      return;
    }
    lineLinks(text, index + 1, known, answer);
  });
  return answer;
}

/** Applies a simple numbered name template to one entry in a batch. */
export function nameFromPattern(pattern: string, index: number): string | undefined {
  const text = pattern.trim();
  if (text === "") return undefined;
  return text.replaceAll("{số}", String(index + 1)).replaceAll("{number}", String(index + 1));
}
