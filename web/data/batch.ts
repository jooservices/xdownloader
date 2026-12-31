// The same rules as engine/features/library/src/domain/batch.rs; api/batch-cases.json holds them together.

/** Default maximum number of links expanded from one pattern, matching the engine. */
export const BATCH_LIMIT = 10_000;

/** Why a batch pattern could not be expanded. */
export type BatchError =
  | { kind: "too_many"; limit: number }
  | { kind: "pattern"; position: number };

/** Result of expanding a single batch pattern. */
export type BatchExpanded =
  | { ok: true; links: string[] }
  | { ok: false; error: BatchError };

/** One non-blank, non-comment line parsed from pasted batch text. */
export type BatchLine =
  | { ok: true; value: string; line: number }
  | { ok: false; line: number };

type Range =
  | { kind: "number"; start: bigint; width: number; count: bigint }
  | { kind: "letter"; start: number; count: bigint };

interface Segment {
  text: string;
  range: Range;
  index: bigint;
}

interface Parts {
  segments: Segment[];
  tail: string;
}

const ENCODER = new TextEncoder();
const MAX_U64 = (1n << 64n) - 1n;
const ASCII_DIGITS = /^[0-9]+$/;
const ASCII_LETTER = /^[A-Za-z]$/;
const EDGE_SPACE = /^\p{White_Space}+|\p{White_Space}+$/gu;
const REJECTED_CHAR = /[\p{White_Space}\p{Cc}]/u;

function utf8Offset(text: string, index: number): number {
  return ENCODER.encode(text.slice(0, index)).length;
}

function parseDigits(text: string): bigint | undefined {
  if (!ASCII_DIGITS.test(text)) return undefined;
  const value = BigInt(text);
  return value <= MAX_U64 ? value : undefined;
}

function numberRange(left: string, right: string): Range | undefined {
  const start = parseDigits(left);
  const end = parseDigits(right);
  if (start === undefined || end === undefined || start > end) return undefined;
  return {
    kind: "number",
    start,
    width: Math.max(left.length, right.length),
    count: end - start + 1n,
  };
}

function oneLetter(text: string): number | undefined {
  if (!ASCII_LETTER.test(text)) return undefined;
  return text.charCodeAt(0);
}

function letterRange(left: string, right: string): Range | undefined {
  const start = oneLetter(left);
  const end = oneLetter(right);
  if (start === undefined || end === undefined) return undefined;
  if (start > end || (start >= 97) !== (end >= 97)) return undefined;
  return {
    kind: "letter",
    start,
    count: BigInt(end - start + 1),
  };
}

function rangeOf(inner: string): Range | undefined {
  const dash = inner.indexOf("-");
  if (dash < 0) return undefined;
  const left = inner.slice(0, dash);
  const right = inner.slice(dash + 1);
  return numberRange(left, right) ?? letterRange(left, right);
}

function formatRange(range: Range, index: bigint): string {
  if (range.kind === "number") {
    return (range.start + index).toString().padStart(range.width, "0");
  }
  return String.fromCharCode(range.start + Number(index));
}

function parseParts(pattern: string): { ok: true; parts: Parts } | { ok: false; position: number } {
  const segments: Segment[] = [];
  let current = "";
  let cursor = 0;

  while (true) {
    const open = pattern.indexOf("[", cursor);
    if (open < 0) break;
    current += pattern.slice(cursor, open);
    const close = pattern.indexOf("]", open + 1);
    if (close < 0) return { ok: false, position: utf8Offset(pattern, open) };
    const inner = pattern.slice(open + 1, close);
    const range = rangeOf(inner);
    if (range !== undefined) {
      segments.push({ text: current, range, index: 0n });
      current = "";
    } else if (inner.includes("-")) {
      return { ok: false, position: utf8Offset(pattern, open) };
    } else {
      current += `[${inner}]`;
    }
    cursor = close + 1;
  }

  return { ok: true, parts: { segments, tail: current + pattern.slice(cursor) } };
}

function countLinks(segments: readonly Segment[], limit: number): number | undefined {
  const cap = BigInt(limit);
  let total = 1n;
  if (total > cap) return undefined;
  for (const segment of segments) {
    total *= segment.range.count;
    if (total > cap) return undefined;
  }
  return Number(total);
}

function render(parts: Parts): string {
  let out = "";
  for (const segment of parts.segments) {
    out += segment.text + formatRange(segment.range, segment.index);
  }
  return out + parts.tail;
}

function step(reversed: readonly Segment[]): void {
  for (const segment of reversed) {
    segment.index += 1n;
    if (segment.index < segment.range.count) return;
    segment.index = 0n;
  }
}

function generate(parts: Parts, total: number): string[] {
  const reversed = parts.segments.toReversed();
  const out: string[] = [];
  while (out.length < total) {
    out.push(render(parts));
    step(reversed);
  }
  return out;
}

/** Expands a numbered or lettered bracket pattern into its links. */
export function expand(pattern: string, limit: number = BATCH_LIMIT): BatchExpanded {
  const parsed = parseParts(pattern);
  if (!parsed.ok) {
    return { ok: false, error: { kind: "pattern", position: parsed.position } };
  }
  const total = countLinks(parsed.parts.segments, limit);
  if (total === undefined) {
    return { ok: false, error: { kind: "too_many", limit } };
  }
  return { ok: true, links: generate(parsed.parts, total) };
}

function oneLine(number: number, raw: string): BatchLine | undefined {
  const text = raw.replace(EDGE_SPACE, "");
  if (text.length === 0 || text.startsWith("#")) return undefined;
  if (REJECTED_CHAR.test(text)) return { ok: false, line: number };
  return { ok: true, value: text, line: number };
}

/** Splits pasted text or a `.txt` list into one token per non-blank, non-comment line. */
export function lines(text: string): BatchLine[] {
  const body = text.startsWith("\uFEFF") ? text.slice(1) : text;
  const result: BatchLine[] = [];
  for (const [index, raw] of body.split(/\r?\n/).entries()) {
    const entry = oneLine(index + 1, raw);
    if (entry !== undefined) result.push(entry);
  }
  return result;
}
