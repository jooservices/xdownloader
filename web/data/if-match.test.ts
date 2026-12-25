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

test("a stale If-Match on module settings is 412 and the value stays; a current one is kept", async () => {
  const engine = startEngine();
  engine.setModule("core", { bytes_per_sec: null }, 4);
  const patch = (ifMatch?: string) =>
    fetch(
      new Request("http://engine.test/api/v1/modules/core/settings", {
        method: "PATCH",
        headers: { "content-type": "application/merge-patch+json", ...(ifMatch === undefined ? {} : { "if-match": ifMatch }) },
        body: JSON.stringify({ bytes_per_sec: 5_000_000 }),
      }),
    );
  const stale = await patch('"3"');
  expect(stale.status).toBe(412);
  expect(await stale.json()).toMatchObject({ code: "revision.old" });
  const listed = await fetch(new Request("http://engine.test/api/v1/modules"));
  expect(await listed.json()).toMatchObject([{ id: "core" }]);
  const kept = await fetch(new Request("http://engine.test/api/v1/modules/core/settings"));
  expect(kept.headers.get("etag")).toBe('"4"');
  expect(await kept.json()).toMatchObject({ value: { bytes_per_sec: null } });
  const current = await patch('"4"');
  expect(current.status).toBe(200);
  const again = await fetch(new Request("http://engine.test/api/v1/modules/core/settings"));
  expect(again.headers.get("etag")).toBe('"5"');
  expect(await again.json()).toMatchObject({ value: { bytes_per_sec: 5_000_000 } });
  // A missing or unquoted header is no revision (etag.rs). The settings route applies it; downloads answer 428.
  expect((await patch()).status).toBe(200);
  expect((await patch("4")).status).toBe(200);
  expect((await fetch(new Request("http://engine.test/api/v1/modules/core/settings", { method: "DELETE" }))).status).toBe(404);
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
