import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { SCHEMA, SPEC, main, render } from "./generate-lib.mjs";

const DOCUMENT = `openapi: 3.1.0
info: {title: t, version: "1"}
paths: {}
components:
  schemas:
    Item:
      type: object
      properties: {name: {type: string}}
`;

let folder = "";
let spec: URL;
let target: URL;
let lines: string[];
const out = { error: (text: string) => void lines.push(text) };

beforeEach(async () => {
  folder = await mkdtemp(join(tmpdir(), "xd-client-"));
  spec = pathToFileURL(join(folder, "openapi.yaml"));
  target = pathToFileURL(join(folder, "schema.ts"));
  lines = [];
  await writeFile(spec, DOCUMENT);
});

afterEach(async () => {
  await rm(folder, { recursive: true, force: true });
  vi.restoreAllMocks();
});

test("generating writes the types and checking then agrees", async () => {
  expect(await main([], spec, target, out)).toBe(0);
  expect(await readFile(target, "utf8")).toContain("name?: string");
  expect(await main(["--check"], spec, target, out)).toBe(0);
  expect(lines).toEqual([]);
});

test("a changed document makes the check fail and name schema.ts", async () => {
  await main([], spec, target, out);
  await writeFile(spec, DOCUMENT.replace("{name: {type: string}}", "{name: {type: string}, size: {type: integer}}"));
  expect(await main(["--check"], spec, target, out)).toBe(1);
  expect(lines.join("\n")).toContain("web/api-client/schema.ts");
});

test("a missing schema fails the check and windows line ends do not matter", async () => {
  expect(await main(["--check"], spec, target, out)).toBe(1);
  await writeFile(target, (await render(spec)).replaceAll("\n", "\r\n"));
  expect(await main(["--check"], spec, target, out)).toBe(0);
});

test("the committed schema.ts is what the committed document gives", async () => {
  expect(await main(["--check"], SPEC, SCHEMA, out)).toBe(0);
});

test("the entry file reports the result as the exit code", async () => {
  const before = process.argv;
  process.argv = [before[0] ?? "node", "generate.mjs", "--check"];
  process.exitCode = undefined;
  await import("./generate.mjs");
  expect(process.exitCode).toBe(0);
  process.exitCode = undefined;
  process.argv = before;
});
