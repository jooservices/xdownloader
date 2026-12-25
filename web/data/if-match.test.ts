import { expect, test } from "vitest";
import { ifMatch } from "./if-match.ts";
import { download, startEngine } from "./testkit.ts";

test('AC2: revision 4 builds If-Match as "4"', () => {
  expect(ifMatch(4)).toBe('"4"');
  expect(ifMatch("4")).toBe('"4"');
});

test("an ETag already read from the engine is sent unchanged, and an absent one stays empty", () => {
  expect(ifMatch('"4"')).toBe('"4"');
  expect(ifMatch("")).toBe("");
});

test("AC1: an unquoted If-Match is refused with 428 revision.missing", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 4, { note: "" }));
  const response = await fetch(
    new Request("http://engine.test/api/v1/downloads/a", {
      method: "PATCH",
      headers: { "content-type": "application/json", "if-match": "4" },
      body: JSON.stringify({ note: "x" }),
    }),
  );
  expect(response.status).toBe(428);
  expect(await response.json()).toMatchObject({ code: "revision.missing" });
  expect(engine.downloads.get("a")?.revision).toBe(4);
});
