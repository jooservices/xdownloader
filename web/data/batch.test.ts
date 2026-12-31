import { describe, expect, it } from "vitest";
import rawCases from "../../api/batch-cases.json?raw";
import { BATCH_LIMIT, expand, lines, type BatchExpanded, type BatchLine } from "./batch.ts";

interface ExpandCase {
  name: string;
  pattern: string;
  limit: number;
  links?: string[];
  tooMany?: number;
  patternError?: number;
}

interface LineEntry {
  ok?: string;
  err?: number;
}

interface LinesCase {
  name: string;
  text: string;
  entries: LineEntry[];
}

interface Table {
  expand: ExpandCase[];
  lines: LinesCase[];
}

const TABLE = JSON.parse(rawCases) as Table;

function expectedExpand(entry: ExpandCase): BatchExpanded {
  if (entry.tooMany !== undefined) {
    return { ok: false, error: { kind: "too_many", limit: entry.tooMany } };
  }
  if (entry.patternError !== undefined) {
    return { ok: false, error: { kind: "pattern", position: entry.patternError } };
  }
  return { ok: true, links: entry.links ?? [] };
}

function normalizeLines(entries: BatchLine[]): LineEntry[] {
  return entries.map((entry) => (entry.ok ? { ok: entry.value } : { err: entry.line }));
}

describe("batch expand", () => {
  it.each(TABLE.expand)("AC1: $name", (entry) => {
    expect(expand(entry.pattern, entry.limit), entry.name).toEqual(expectedExpand(entry));
  });

  it("AC1: uses the 10_000 default limit when none is given", () => {
    expect(BATCH_LIMIT).toBe(10_000);
    expect(expand("file[1-3].zip")).toEqual({
      ok: true,
      links: ["file1.zip", "file2.zip", "file3.zip"],
    });
    const exact = expand("[0000-9999]");
    expect(exact.ok).toBe(true);
    if (exact.ok) {
      expect(exact.links).toHaveLength(BATCH_LIMIT);
      expect(exact.links[0]).toBe("0000");
      expect(exact.links[BATCH_LIMIT - 1]).toBe("9999");
    }
    expect(expand("[0-10000]")).toEqual({
      ok: false,
      error: { kind: "too_many", limit: BATCH_LIMIT },
    });
  });

  it("AC1: expands 100 zero-padded links and 50 product links", () => {
    const numbered = expand("https://a.com/img[001-100].jpg", BATCH_LIMIT);
    expect(numbered.ok).toBe(true);
    if (numbered.ok) {
      expect(numbered.links).toHaveLength(100);
      expect(numbered.links[0]).toBe("https://a.com/img001.jpg");
      expect(numbered.links[99]).toBe("https://a.com/img100.jpg");
    }
    const product = expand("[1-10][1-5]", 50);
    expect(product.ok).toBe(true);
    if (product.ok) {
      expect(product.links).toHaveLength(50);
    }
  });
});

describe("batch lines", () => {
  it.each(TABLE.lines)("AC1: $name", (entry) => {
    expect(normalizeLines(lines(entry.text)), entry.name).toEqual(entry.entries);
  });

  it("AC1: preserves 1-based source line numbers on valid and invalid lines", () => {
    expect(lines("\n# comment\nhttps://a.com/a\nbad line\nhttps://a.com/b")).toEqual([
      { ok: true, value: "https://a.com/a", line: 3 },
      { ok: false, line: 4 },
      { ok: true, value: "https://a.com/b", line: 5 },
    ]);
  });
});
