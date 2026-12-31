import { expect, test } from "vitest";
import { allGoing, removeFiles, runOperation, undoOperation } from "./operations.ts";
import { store } from "./store.ts";
import { download, operation, replyJson, replyProblem, startEngine } from "./testkit.ts";

test("pause and resume send the ids, or the filter when everything that fits is meant", async () => {
  const engine = startEngine();
  expect(await runOperation("pause", { ids: ["a", "b"] })).toMatchObject({ kind: "done", id: "op_1", results: [{ id: "a", ok: true }, { id: "b", ok: true }] });
  expect(await runOperation("resume", { filter: "state:paused" })).toMatchObject({ kind: "done" });
  expect(engine.operations).toEqual([
    { action: "pause", ids: ["a", "b"] },
    { action: "resume", filter: "state:paused" },
  ]);
});

test("remove says what happens to the files", async () => {
  const engine = startEngine();
  await removeFiles({ ids: ["a"] }, "trash");
  expect(engine.operations).toEqual([{ action: "remove", ids: ["a"], files: "trash" }]);
});

test("the answer keeps the end of the undo time, and none when the engine gives none", async () => {
  const engine = startEngine();
  const done = await runOperation("remove", { ids: ["a"] });
  expect(done.kind === "done" && done.undoUntil).toBeGreaterThan(Date.now());
  engine.operating((body) => replyJson(operation(body, { undo_until: null }), 202));
  const none = await runOperation("remove", { ids: ["a"] });
  expect(none).toMatchObject({ kind: "done", undoUntil: null });
});

test("the problem of an item is kept in its result", async () => {
  const engine = startEngine();
  const problem = { type: "x", status: 404, code: "download.missing", values: {}, request_id: "r" };
  engine.operating((body) => replyJson(operation(body, { results: [{ id: "a", ok: true, problem: null }, { id: "b", ok: false, problem }] }), 202));
  const done = await runOperation("remove", { ids: ["a", "b"] });
  expect(done.kind === "done" && done.results.map((r) => [r.id, r.ok, r.code])).toEqual([["a", true, null], ["b", false, "download.missing"]]);
});

test("a denied item keeps the code the gate names, and a missing values object is empty", async () => {
  const engine = startEngine();
  const named = { type: "x", status: 403, code: "gate.denied", values: { code: "engine.not_ready" }, request_id: "r" };
  const bare = { type: "x", status: 403, code: "gate.denied", request_id: "r" };
  engine.operating((body) => replyJson(operation(body, {
    results: [
      { id: "a", ok: false, problem: named },
      { id: "b", ok: false, problem: bare },
      { id: "c", ok: true, problem: null },
    ],
  }), 202));
  const done = await runOperation("remove", { ids: ["a", "b", "c"] });
  expect(done.kind === "done" && done.results.map((item) => [item.id, item.code, item.values])).toEqual([
    ["a", "gate.denied", { code: "engine.not_ready" }],
    ["b", "gate.denied", {}],
    ["c", null, {}],
  ]);
});

test("a refusal and an engine that does not answer are failures with a code", async () => {
  const engine = startEngine();
  engine.operating(() => replyProblem(422, "operation.invalid"));
  expect(await runOperation("pause", { ids: [] })).toEqual({ kind: "failed", code: "operation.invalid" });
  engine.operating(() => {
    throw new TypeError("no answer");
  });
  expect(await runOperation("pause", { ids: ["a"] })).toEqual({ kind: "failed", code: "engine.unreachable" });
});

test("undo posts a reversal of the operation", async () => {
  const engine = startEngine();
  expect(await undoOperation("op_7")).toEqual({ kind: "saved" });
  expect(engine.reversals).toEqual(["op_7"]);
  engine.reversing(() => replyProblem(410, "operation.expired"));
  expect(await undoOperation("op_7")).toEqual({ kind: "failed", code: "operation.expired" });
});

test("one key pauses only what all goes; a download that is not known counts as not going", () => {
  store.seed([download("a", 1, { state: "running" }), download("b", 1, { state: "queued" }), download("c", 1, { state: "paused" })]);
  expect(allGoing(["a", "b"])).toBe(true);
  expect(allGoing(["a", "c"])).toBe(false);
  expect(allGoing(["a", "unknown"])).toBe(false);
});
