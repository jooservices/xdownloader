import { expect, test } from "vitest";
import { useRowActions } from "./actions.ts";
import { download, startEngine } from "./testkit.ts";
import type { Download } from "./store.ts";

const item = download("a", 1, { url: "https://x.test/f.iso", target: { root: "r1", folder: "Video", name: null } }) as Download;

test("open posts what to open for the download", async () => {
  const engine = startEngine();
  const actions = useRowActions();
  expect(await actions.open("a", "folder")).toEqual({ kind: "done" });
  expect(await actions.open("a", "file")).toEqual({ kind: "done" });
  expect(engine.openings).toEqual([
    { id: "a", body: { what: "folder" } },
    { id: "a", body: { what: "file" } },
  ]);
});

test("open reports the code of the engine and an engine that does not answer", async () => {
  const engine = startEngine();
  engine.openingAnswers.push(403, "down");
  expect(await useRowActions().open("a", "file")).toEqual({ kind: "failed", code: "test.403" });
  expect(await useRowActions().open("a", "file")).toEqual({ kind: "failed", code: "engine.unreachable" });
});

test("again posts the same link to the same place with replace and a new key each time", async () => {
  const engine = startEngine();
  expect(await useRowActions().again(item)).toEqual({ kind: "done" });
  await useRowActions().again(item);
  expect(engine.created.map((c) => c.body)).toEqual(
    Array(2).fill({ url: "https://x.test/f.iso", target: item.target, on_duplicate: "replace" }),
  );
  const [first, second] = engine.created.map((c) => c.key);
  expect(first).toBeTruthy();
  expect(first).not.toBe(second);
});

test("again reports a refusal", async () => {
  const engine = startEngine();
  engine.creating(() => new Response(JSON.stringify({ type: "x", status: 409, code: "file.exists", values: {}, request_id: "r" }), { status: 409, headers: { "content-type": "application/problem+json" } }));
  expect(await useRowActions().again(item)).toEqual({ kind: "failed", code: "file.exists" });
});
