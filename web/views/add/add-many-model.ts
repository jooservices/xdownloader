import { BATCH_LIMIT, batchLines, expandBatch } from "@xdownloader/data";

export type BatchLink = { url: string; line: number };
export type ParsedBatch = { links: BatchLink[]; invalid: number[]; duplicates: number[]; tooMany: boolean };

const SCHEMES = new Set(["http:", "https:", "ftp:", "sftp:", "magnet:"]);

function validLink(text: string): boolean {
  try {
    const parsed = new URL(text);
    return SCHEMES.has(parsed.protocol) && (parsed.protocol === "magnet:" || parsed.hostname !== "");
  } catch {
    return false;
  }
}

function canonical(text: string): string {
  return new URL(text).href;
}

function lineLinks(text: string, line: number, known: Set<string>, answer: ParsedBatch): void {
  const expanded = expandBatch(text, BATCH_LIMIT);
  if (!expanded.ok) {
    if (expanded.error.kind === "too_many") answer.tooMany = true;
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

/** Parses pasted text and expands ranges with the engine's own batch rules. */
export function parseBatchText(source: string): ParsedBatch {
  const answer: ParsedBatch = { links: [], invalid: [], duplicates: [], tooMany: false };
  const known = new Set<string>();
  for (const entry of batchLines(source)) {
    if (!entry.ok) {
      answer.invalid.push(entry.line);
      continue;
    }
    lineLinks(entry.value, entry.line, known, answer);
  }
  return answer;
}

/** Applies a simple numbered name template to one entry in a batch. */
export function nameFromPattern(pattern: string, index: number): string | undefined {
  const text = pattern.trim();
  if (text === "") return undefined;
  return text.replaceAll("{số}", String(index + 1)).replaceAll("{number}", String(index + 1));
}
