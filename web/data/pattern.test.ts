import { describe, expect, it } from "vitest";
import cases from "../../api/pattern-cases.json?raw";
import { expand, type Expanded, type Words } from "./pattern.ts";

interface Case {
  name: string;
  pattern: string;
  words: Words;
  path?: string;
  windowsPath?: string;
  unknownWord?: string;
  outside?: true;
}

const WORDS: Words = {
  kind: "Video",
  year: "2027",
  month: "01",
  site: "example.org",
  name: "clip.mp4",
};

const ENCODER = new TextEncoder();
const DECODER = new TextDecoder("utf-8", { fatal: true });
const ROOM = 246;

function expectedOf(entry: Case): Expanded {
  if (entry.unknownWord !== undefined) return { unknownWord: entry.unknownWord };
  if (entry.outside) return { outside: true };
  return { path: entry.path ?? "" };
}

describe("expand", () => {
  it.each(JSON.parse(cases) as Case[])("AC1: $name", (entry) => {
    expect(expand(entry.pattern, entry.words), entry.name).toEqual(expectedOf(entry));
  });

  it("AC1: shortens a 300-byte ASCII part and keeps a short extension", () => {
    expect(expand("{name}", { ...WORDS, name: "a".repeat(300) })).toEqual({
      path: "a".repeat(ROOM),
    });
    expect(expand("{name}", { ...WORDS, name: `${"a".repeat(296)}.mp4` })).toEqual({
      path: `${"a".repeat(ROOM - 4)}.mp4`,
    });
    expect(expand("{name}", { ...WORDS, name: "a".repeat(ROOM) })).toEqual({
      path: "a".repeat(ROOM),
    });
    expect(expand("{name}", { ...WORDS, name: "a".repeat(ROOM + 1) })).toEqual({
      path: "a".repeat(ROOM),
    });
  });

  it("AC1: cuts an ending over half the room, keeps leading dots, and trims cut stems", () => {
    expect(expand("{name}", { ...WORDS, name: `a.${"b".repeat(300)}` })).toEqual({
      path: `a.${"b".repeat(ROOM - 2)}`,
    });
    expect(expand("{name}", { ...WORDS, name: `${"a".repeat(200)}.${"b".repeat(122)}` })).toEqual({
      path: `${"a".repeat(ROOM - 123)}.${"b".repeat(122)}`,
    });
    expect(expand("{name}", { ...WORDS, name: `${"a".repeat(200)}.${"b".repeat(123)}` })).toEqual({
      path: `${"a".repeat(200)}.${"b".repeat(ROOM - 201)}`,
    });
    expect(expand("{name}", { ...WORDS, name: `.${"a".repeat(300)}` })).toEqual({
      path: `.${"a".repeat(ROOM - 1)}`,
    });
    expect(expand("{name}", { ...WORDS, name: `${" ".repeat(300)}x.txt` })).toEqual({
      path: "download.txt",
    });
    expect(expand("{name}", { ...WORDS, name: `${" ".repeat(300)}x` })).toEqual({
      path: "download",
    });
    expect(expand("{name}", { ...WORDS, name: `a${" ".repeat(250)}x.txt` })).toEqual({
      path: "a.txt",
    });
  });

  it("AC2: shortens a 300-byte Vietnamese part to at most 246 UTF-8 bytes without cutting a character", () => {
    const vietnamese = "đề-tài".repeat(30);
    expect(ENCODER.encode(vietnamese).length).toBe(300);

    const result = expand("{name}", { ...WORDS, name: vietnamese });
    expect(result).toEqual({ path: `${"đề-tài".repeat(24)}đề-` });
    if ("path" in result) {
      const bytes = ENCODER.encode(result.path);
      expect(bytes.length).toBeLessThanOrEqual(ROOM);
      expect(DECODER.decode(bytes)).toBe(result.path);
      expect(result.path.isWellFormed()).toBe(true);
    }

    const boundary = expand("{name}", { ...WORDS, name: `${"a".repeat(245)}ả${"b".repeat(50)}` });
    expect(boundary).toEqual({ path: "a".repeat(245) });
    if ("path" in boundary) {
      const bytes = ENCODER.encode(boundary.path);
      expect(bytes.length).toBeLessThanOrEqual(ROOM);
      expect(DECODER.decode(bytes)).toBe(boundary.path);
      expect(boundary.path.isWellFormed()).toBe(true);
    }

    const surrogate = expand("{name}", { ...WORDS, name: `${"a".repeat(243)}😀${"b".repeat(20)}` });
    expect(surrogate).toEqual({ path: "a".repeat(243) });
    if ("path" in surrogate) {
      const bytes = ENCODER.encode(surrogate.path);
      expect(bytes.length).toBeLessThanOrEqual(ROOM);
      expect(surrogate.path.isWellFormed()).toBe(true);
    }
  });
});
