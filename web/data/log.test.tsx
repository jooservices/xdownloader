// @vitest-environment happy-dom
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test } from "vitest";
import { useDownloadLog } from "./log.ts";
import { startEngine, stubRequest } from "./testkit.ts";

stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;

const entry = (code: string) => ({ at: "2026-01-01T00:00:00Z", count: 1, code, values: {} });

beforeEach(() => {
  engine = startEngine();
});

afterEach(cleanup);

const hook = (id: string) => renderHook((p: { id: string; stamp: string }) => useDownloadLog(p.id, p.stamp), { initialProps: { id, stamp: "1" } });

test("reads every page of the log in order", async () => {
  engine.logs.set("a", [[entry("one")], [entry("two")]]);
  const { result } = hook("a");
  expect(result.current).toBeUndefined();
  await waitFor(() => expect(result.current?.map((e) => e.code)).toEqual(["one", "two"]));
});

test("a download without a log has an empty one", async () => {
  const { result } = hook("none");
  await waitFor(() => expect(result.current).toEqual([]));
});

test("a new stamp reads again, and a failed read keeps what was read", async () => {
  engine.logs.set("a", [[entry("one")]]);
  const { result, rerender } = hook("a");
  await waitFor(() => expect(result.current).toHaveLength(1));
  engine.logs.set("a", [[entry("one"), entry("two")]]);
  rerender({ id: "a", stamp: "2" });
  await waitFor(() => expect(result.current).toHaveLength(2));
  engine.logs.delete("a");
  rerender({ id: "a", stamp: "3" });
  await waitFor(() => expect(engine.calls).toHaveLength(3));
  expect(result.current).toHaveLength(2);
});

test("the log of another download is never shown", async () => {
  engine.logs.set("a", [[entry("one")]]);
  const { result, rerender } = hook("a");
  await waitFor(() => expect(result.current).toHaveLength(1));
  rerender({ id: "b", stamp: "1" });
  expect(result.current).toBeUndefined();
  await waitFor(() => expect(result.current).toEqual([]));
});
