import { expect, test, vi } from "vitest";
import { createStore, store as shared } from "./store.ts";
import { download, progress, startEngine } from "./testkit.ts";

test("a changed event loads the download again and tells only its watchers", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 2));
  const s = createStore();
  const mine = vi.fn();
  const other = vi.fn();
  s.watchDownload("a", mine);
  s.watchDownload("b", other);
  await s.apply({ kind: "changed", id: "a", revision: 2 });
  expect(s.download("a")?.revision).toBe(2);
  expect(mine).toHaveBeenCalledTimes(1);
  expect(other).not.toHaveBeenCalled();
});

test("an event not newer than the stored revision loads nothing", async () => {
  const engine = startEngine();
  const s = createStore();
  engine.downloads.set("a", download("a", 3));
  await s.apply({ kind: "changed", id: "a", revision: 3 });
  const calls = engine.calls.length;
  await s.apply({ kind: "changed", id: "a", revision: 3 });
  await s.apply({ kind: "changed", id: "a", revision: 2 });
  expect(engine.calls).toHaveLength(calls);
  await s.apply({ kind: "changed", id: "a" });
  expect(engine.calls).toHaveLength(calls + 1);
  await s.apply({ kind: "changed", id: "a", revision: 4 });
  expect(engine.calls).toHaveLength(calls + 2);
});

test("a removed event drops the download; an event without id or other kinds do nothing", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a"));
  const s = createStore();
  await s.ensure("a");
  const watcher = vi.fn();
  s.watchDownload("a", watcher);
  await s.apply({ kind: "module", name: "x.y", version: 1 });
  await s.apply({ kind: "removed" });
  expect(s.download("a")).toBeDefined();
  await s.apply({ kind: "removed", id: "a" });
  expect(s.download("a")).toBeUndefined();
  expect(watcher).toHaveBeenCalledTimes(1);
});

test("a completed or failed event carries no revision and still loads the download again", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 2));
  const s = createStore();
  await s.ensure("a");
  const mine = vi.fn();
  s.watchDownload("a", mine);
  engine.downloads.set("a", { ...download("a", 3), state: "completed", size: 10 });
  await s.apply({ kind: "completed", id: "a" });
  expect(s.download("a")).toMatchObject({ revision: 3, state: "completed", size: 10 });
  engine.downloads.set("a", { ...download("a", 4), state: "failed" });
  await s.apply({ kind: "failed", id: "a", failure: { code: "source.interrupted", values: {} } });
  expect(s.download("a")?.state).toBe("failed");
  expect(mine).toHaveBeenCalledTimes(2);
  await s.apply({ kind: "completed" });
  expect(mine).toHaveBeenCalledTimes(2);
});

test("a download that has ended shows no progress frame, also one that comes after the end", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 2));
  const s = createStore();
  await s.ensure("a");
  s.setProgress([progress("a", 0)]);
  expect(s.progress("a")).toMatchObject({ done: 0 });
  engine.downloads.set("a", { ...download("a", 3), state: "completed", size: 10 });
  await s.apply({ kind: "completed", id: "a" });
  expect(s.progress("a")).toBeUndefined();
  s.setProgress([progress("a", 0)]);
  expect(s.progress("a")).toBeUndefined();
  engine.downloads.set("a", { ...download("a", 4), state: "failed" });
  await s.apply({ kind: "failed", id: "a", failure: { code: "source.interrupted", values: {} } });
  expect(s.progress("a")).toBeUndefined();
  expect(s.progress("other")).toBeUndefined();
});

test("ensure reads a missing download once and a 404 removes it", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a"));
  const s = createStore();
  await s.ensure("a");
  await s.ensure("a");
  expect(engine.calls).toHaveLength(1);
  engine.downloads.delete("a");
  await s.apply({ kind: "changed", id: "a", revision: 9 });
  expect(s.download("a")).toBeUndefined();
});

test("a failed read keeps what is there", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a"));
  const s = createStore();
  await s.ensure("a");
  vi.stubGlobal("fetch", async () => new Response("x", { status: 500 }));
  await s.apply({ kind: "changed", id: "a", revision: 5 });
  vi.stubGlobal("fetch", async () => Promise.reject(new TypeError("down")));
  await s.apply({ kind: "changed", id: "a", revision: 6 });
  expect(s.download("a")?.revision).toBe(1);
});

test("reload follows every page, keeps newer data and reads the rest alone", async () => {
  const engine = startEngine();
  engine.pages.push([download("a", 1), download("n", 1)], [download("b")]);
  const s = createStore();
  engine.downloads.set("old", download("old"));
  engine.downloads.set("gone", download("gone"));
  engine.downloads.set("n", download("n", 5));
  await s.ensure("old");
  await s.ensure("gone");
  await s.ensure("n");
  engine.downloads.delete("gone");
  const watcher = vi.fn();
  s.watchDownload("a", watcher);
  await s.reloadAll();
  expect([s.download("a"), s.download("b"), s.download("old"), s.download("gone")].map((d) => d?.id)).toEqual(["a", "b", "old", undefined]);
  expect(s.download("n")?.revision).toBe(5);
  expect(watcher).toHaveBeenCalledTimes(1);
  expect(engine.calls.filter((c) => c.query.includes("cursor=1"))).toHaveLength(1);
});

test("a failed reload keeps the old list", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a"));
  const s = createStore();
  await s.ensure("a");
  vi.stubGlobal("fetch", async () => new Response("x", { status: 500 }));
  await s.reloadAll();
  vi.stubGlobal("fetch", async () => Promise.reject(new TypeError("down")));
  await s.reloadAll();
  expect(s.download("a")).toBeDefined();
});

test("progress and connection reach their own watchers; unwatching stops them", () => {
  const s = createStore();
  const p = vi.fn();
  const c = vi.fn();
  const off = s.watchProgress("a", p);
  s.watchConnection(c);
  s.setProgress([progress("a", 5), progress("b", 6)]);
  s.setConnection("offline");
  expect([s.progress("a")?.done, s.progress("b")?.done, s.connection()]).toEqual([5, 6, "offline"]);
  off();
  s.setProgress([progress("a", 7)]);
  expect([p.mock.calls.length, c.mock.calls.length]).toEqual([1, 1]);
});

test("the shared store starts empty", () => {
  expect(shared.download("none")).toBeUndefined();
});

test("change sends one PATCH with If-Match of the revision it holds and keeps the answer", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 4));
  const s = createStore();
  await s.ensure("a");
  expect(await s.change("a", { note: "x" })).toEqual({ kind: "saved" });
  expect(engine.patches).toEqual([{ id: "a", ifMatch: '"4"', body: { note: "x" } }]);
  expect(s.download("a")?.revision).toBe(5);
});

test("change on a download it does not hold sends nothing", async () => {
  const engine = startEngine();
  expect(await createStore().change("none", {})).toEqual({ kind: "failed", code: "download.missing" });
  expect(engine.patches).toEqual([]);
});

test("a 412 reads the newer download and says conflict; nothing is sent again", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 4));
  const s = createStore();
  await s.ensure("a");
  engine.downloads.set("a", download("a", 7, { name: "newer" }));
  engine.patchAnswers.push(412);
  expect(await s.change("a", { note: "x" })).toEqual({ kind: "conflict" });
  expect(s.download("a")?.name).toBe("newer");
  expect(engine.patches).toHaveLength(1);
});

test("another problem gives its code; no answer gives engine.unreachable; an empty answer fails", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 1));
  const s = createStore();
  await s.ensure("a");
  engine.patchAnswers.push(422, "down", 204);
  expect(await s.change("a", {})).toEqual({ kind: "failed", code: "test.422" });
  expect(await s.change("a", {})).toEqual({ kind: "failed", code: "engine.unreachable" });
  expect(await s.change("a", {})).toEqual({ kind: "failed", code: "answer.empty" });
});
