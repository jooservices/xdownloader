import { describe, expect, test } from "vitest";
import { nameFromPattern, parseBatchText, type BatchLink } from "../views/add/add-many-model.ts";

const url = (name: string) => `https://example.test/${name}`;

describe("parseBatchText", () => {
  test("AC2 marks the three bad lines in a 200-line paste and keeps the other links", () => {
    const invalid = new Set([12, 40, 99]);
    const text = Array.from({ length: 200 }, (_, index) =>
      invalid.has(index + 1) ? "not a link" : url(`file-${index + 1}.zip`),
    ).join("\n");

    const parsed = parseBatchText(text);

    expect(parsed.invalid).toEqual([12, 40, 99]);
    expect(parsed.duplicates).toEqual([]);
    expect(parsed.links).toHaveLength(197);
    expect(parsed.links[0]?.line).toBe(1);
    expect(parsed.links.at(-1)?.line).toBe(200);
  });

  test("skips blank and comment lines, trims links, and reports duplicate source lines", () => {
    const parsed = parseBatchText(`\uFEFF# list\n\n ${url("a.zip")} \n${url("a.zip")}\n${url("b.zip")}`);

    expect(parsed.links).toEqual([
      { url: url("a.zip"), line: 3 },
      { url: url("b.zip"), line: 5 },
    ] satisfies BatchLink[]);
    expect(parsed.duplicates).toEqual([4]);
    expect(parsed.invalid).toEqual([]);
  });

  test("keeps the same line numbers across LF and CRLF files and rejects lone CR inside a line", () => {
    const parsed = parseBatchText(`${url("a.zip")}\r\n${url("b.zip")}\r${url("c.zip")}\n${url("d.zip")}\r`);

    expect(parsed.links).toEqual([
      { url: url("a.zip"), line: 1 },
      { url: url("d.zip"), line: 3 },
    ] satisfies BatchLink[]);
    expect(parsed.invalid).toEqual([2]);
  });

  test("expands padded and letter ranges in the order the engine uses", () => {
    const padded = parseBatchText("https://example.test/image[001-003].jpg");
    const letters = parseBatchText("https://example.test/file[a-c].zip");

    expect(padded.links.map((item) => item.url)).toEqual([
      "https://example.test/image001.jpg",
      "https://example.test/image002.jpg",
      "https://example.test/image003.jpg",
    ]);
    expect(letters.links.map((item) => item.url)).toEqual([
      "https://example.test/filea.zip",
      "https://example.test/fileb.zip",
      "https://example.test/filec.zip",
    ]);
  });

  test("keeps bracketed addresses literal and marks whitespace, bad protocols, and invalid hosts", () => {
    const parsed = parseBatchText("http://[::1]/file\nhttps://example.test/file one\nmailto:a@example.test\nhttps://");

    expect(parsed.links).toEqual([{ url: "http://[::1]/file", line: 1 }]);
    expect(parsed.invalid).toEqual([2, 3, 4]);
  });

  test("rejects malformed ranges as invalid lines and reports a range over the limit", () => {
    const malformed = parseBatchText("https://example.test/file[1-x].zip");
    const unterminated = parseBatchText("https://example.test/file[1-3.zip");
    const tooMany = parseBatchText("https://example.test/file[1-10001].zip");

    expect(malformed.links).toEqual([]);
    expect(malformed.invalid).toEqual([1]);
    expect(unterminated.links).toEqual([]);
    expect(unterminated.invalid).toEqual([1]);
    expect(tooMany.tooMany).toBe(true);
    expect(tooMany.invalid).toEqual([1]);
    expect(tooMany.links).toEqual([]);
  });

  test("stops a cartesian expansion when multiple ranges exceed the limit", () => {
    const tooMany = parseBatchText("https://example.test/[001-101]/[001-100].zip");

    expect(tooMany.tooMany).toBe(true);
    expect(tooMany.invalid).toEqual([1]);
    expect(tooMany.links).toEqual([]);
  });

  test("supports multiple ascending ranges and rejects descending and mixed-case ranges as invalid", () => {
    const multiple = parseBatchText("https://example.test/[a-b]/file[01-02].zip");
    const descending = parseBatchText("https://example.test/file[3-1].zip");
    const mixed = parseBatchText("https://example.test/file[a-C].zip");
    const descendingLetters = parseBatchText("https://example.test/file[c-a].zip");

    expect(multiple.links.map((item) => item.url)).toEqual([
      "https://example.test/a/file01.zip",
      "https://example.test/a/file02.zip",
      "https://example.test/b/file01.zip",
      "https://example.test/b/file02.zip",
    ]);
    expect(descending.links).toEqual([]);
    expect(descending.invalid).toEqual([1]);
    expect(mixed.links).toEqual([]);
    expect(mixed.invalid).toEqual([1]);
    expect(descendingLetters.links).toEqual([]);
    expect(descendingLetters.invalid).toEqual([1]);
  });

  test("marks malformed brackets, unsupported schemes, and empty-host sftp links invalid, and formats name patterns", () => {
    const parsed = parseBatchText(
      "https://example.test/file[1-2-3].zip\nhttps://example.test/file[1-].zip\nmagnet:?xt=urn:btih:abc\ndata:text/plain,abc\nsftp:///missing-host",
    );

    expect(parsed.links).toEqual([{ url: "magnet:?xt=urn:btih:abc", line: 3 }]);
    expect(parsed.invalid).toEqual([1, 2, 4, 5]);
    expect(nameFromPattern("  image-{number}-{số}  ", 2)).toBe("image-3-3");
    expect(nameFromPattern("   ", 0)).toBeUndefined();
  });
});
