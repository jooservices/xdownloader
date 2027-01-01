// @vitest-environment happy-dom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test } from "vitest";
import { store } from "./store.ts";
import { downloadContentUrl, useDownloadFiles } from "./files.ts";
import { replyJson, replyProblem, startEngine, stubRequest } from "./testkit.ts";

stubRequest();

const entries = [
  { path: "one.jpg", size: 4_000_000, selected: true, done: 0, encrypted: false },
  { path: "two.mov", size: 8_000_000, selected: false, done: 0, encrypted: false },
];

let engine: ReturnType<typeof startEngine>;

beforeEach(() => {
  engine = startEngine();
  engine.files.set("a", entries);
  store.setConnection("open");
});

afterEach(cleanup);

test("the hook reads the file entries and sends PATCH with the paths and selected value", async () => {
  const { result } = renderHook(() => useDownloadFiles("a", "open"));
  expect(result.current.status).toBe("loading");
  await waitFor(() => expect(result.current.entries).toEqual(entries));
  await act(async () => result.current.choose(["two.mov"], true));
  expect(engine.filePatches).toEqual([{ id: "a", body: { paths: ["two.mov"], selected: true } }]);
  expect(result.current.entries[1]?.selected).toBe(true);
});

test("a changed stamp reloads entries for the same download", async () => {
  const { result, rerender } = renderHook((stamp: string) => useDownloadFiles("a", stamp), { initialProps: "one" });
  await waitFor(() => expect(result.current.status).toBe("ready"));
  engine.files.set("a", [{ ...entries[0]!, selected: false }, entries[1]!]);
  rerender("two");
  await waitFor(() => expect(result.current.entries[0]?.selected).toBe(false));
  expect(engine.calls.filter((call) => call.path === "/api/v1/downloads/a/files")).toHaveLength(2);
});

test("a failed read exposes the problem code and retry reads again", async () => {
  engine.fileAnswers.push(422);
  const { result } = renderHook(() => useDownloadFiles("a", "open"));
  await waitFor(() => expect(result.current.code).toBe("zip.damaged"));
  act(() => result.current.reload());
  await waitFor(() => expect(result.current.status).toBe("ready"));
});

test("an empty selection is ignored and a failed PATCH keeps the entries", async () => {
  const { result } = renderHook(() => useDownloadFiles("a", "open"));
  await waitFor(() => expect(result.current.status).toBe("ready"));
  await act(async () => expect(await result.current.choose([], true)).toBe(false));
  engine.fileAnswers.push(409);
  await act(async () => expect(await result.current.choose(["two.mov"], true)).toBe(false));
  expect(result.current.code).toBe("files.fixed");
  expect(result.current.entries).toEqual(entries);
});

test("the pending state rejects a second selection until PATCH answers", async () => {
  let release: ((response: Response) => void) | undefined;
  engine.writingFiles(() => new Promise((resolve) => { release = resolve; }));
  const { result } = renderHook(() => useDownloadFiles("a", "open"));
  await waitFor(() => expect(result.current.status).toBe("ready"));
  let first!: Promise<boolean>;
  await act(async () => { first = result.current.choose(["two.mov"], true); });
  await waitFor(() => expect(result.current.pending).toBe(true));
  await act(async () => expect(await result.current.choose(["one.jpg"], false)).toBe(false));
  await act(async () => release?.(replyJson(entries.map((entry) => entry.path === "two.mov" ? { ...entry, selected: true } : entry))));
  await expect(first).resolves.toBe(true);
  expect(engine.filePatches).toHaveLength(1);
});

test("a late PATCH error for a previous download does not replace the current files", async () => {
  const other = [{ path: "other.jpg", size: 9_000_000, selected: true, done: 0, encrypted: false }];
  engine.files.set("b", other);
  let release: ((response: Response) => void) | undefined;
  engine.writingFiles(() => new Promise((resolve) => { release = resolve; }));
  const { result, rerender } = renderHook((id: string) => useDownloadFiles(id, "open"), { initialProps: "a" });
  await waitFor(() => expect(result.current.status).toBe("ready"));
  let stale!: Promise<boolean>;
  await act(async () => { stale = result.current.choose(["two.mov"], true); });
  await waitFor(() => expect(result.current.pending).toBe(true));
  rerender("b");
  await waitFor(() => expect(result.current.entries).toEqual(other));
  await act(async () => release?.(replyProblem(409, "files.fixed")));
  await expect(stale).resolves.toBe(false);
  expect(result.current.entries).toEqual(other);
  expect(result.current.code).toBe("");
});

test("the hook skips reads while disabled and reports an unreachable engine", async () => {
  const skipped = renderHook(() => useDownloadFiles("a", "offline", false));
  expect(skipped.result.current.status).toBe("loading");
  expect(engine.calls).toEqual([]);
  skipped.unmount();
  engine.fileAnswers.push("down");
  const { result } = renderHook(() => useDownloadFiles("a", "open"));
  await waitFor(() => expect(result.current.code).toBe("engine.unreachable"));
});

test("empty API answers become answer.empty failures", async () => {
  engine.readingFiles(() => new Response(null, { status: 204 }));
  const { result, rerender } = renderHook((id: string) => useDownloadFiles(id, id), { initialProps: "a" });
  await waitFor(() => expect(result.current.code).toBe("answer.empty"));
  engine.readingFiles(() => new Response(JSON.stringify(entries), { status: 200, headers: { "content-type": "application/json" } }));
  rerender("b");
  await waitFor(() => expect(result.current.status).toBe("ready"));
  engine.writingFiles(() => new Response(null, { status: 204 }));
  await act(async () => expect(await result.current.choose(["two.mov"], true)).toBe(false));
  expect(result.current.code).toBe("answer.empty");
});

test("content URLs encode an optional archive path", () => {
  expect(downloadContentUrl("dl_1")).toBe("/api/v1/downloads/dl_1/content");
  expect(downloadContentUrl("dl_1", "folder/a b.mov")).toBe("/api/v1/downloads/dl_1/content?path=folder%2Fa%20b.mov");
});
