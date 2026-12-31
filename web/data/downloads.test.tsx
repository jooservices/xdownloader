import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { BEFORE, PAGE, UNREACHABLE, createListing, useDownloadList, type ListQuery } from "./downloads.ts";
import { store } from "./store.ts";
import { download, replyJson, replyProblem, startEngine } from "./testkit.ts";

const worker = { onmessage: null as ((e: { data: unknown }) => void) | null, postMessage: vi.fn(), start: vi.fn() };
vi.stubGlobal("SharedWorker", class { port = worker; });

afterEach(() => {
  cleanup();
  store.setConnection("open");
});

const ALL: ListQuery = { q: "", filter: "", sort: "-added" };
const rows = (from: number, count: number) => Array.from({ length: count }, (_, at) => download(`d${from + at}`));
const page = (from: number, count: number, total: number, next: string | null = null) => replyJson({ items: rows(from, count), next, total });
// The feed also reads the list when it starts; only the reads of the list view have a limit.
const reads = (engine: ReturnType<typeof startEngine>) => engine.calls.filter((c) => c.path === "/api/v1/downloads" && c.query.includes("limit"));
const settled = () => new Promise((done) => setTimeout(done, 0));

test("the first read asks for the newest first, 100 rows, with no cursor and no skip", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, 3, 3));
  const list = createListing(ALL);
  expect(list.snapshot()).toMatchObject({ status: "loading", total: 0 });
  list.need(0);
  await settled();
  const query = new URLSearchParams(reads(engine)[0]?.query);
  expect([...query.keys()].sort()).toEqual(["limit", "sort"]);
  expect(query.get("sort")).toBe("-added");
  expect(query.get("limit")).toBe(String(PAGE));
  expect(list.snapshot()).toMatchObject({ status: "ready", total: 3 });
  expect(list.at(2)?.id).toBe("d2");
  expect(list.at(3)).toBeUndefined();
});

test("a limit of the query replaces the page size", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, 1, 1));
  createListing({ q: "", filter: "", sort: "-added", limit: 8 }).need(0);
  await settled();
  expect(new URLSearchParams(reads(engine)[0]?.query).get("limit")).toBe("8");
});

test("q and filter are sent along when they are not empty", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, 1, 1));
  createListing({ q: "ubuntu", filter: "state:running", sort: "name" }).need(0);
  await settled();
  const query = new URLSearchParams(reads(engine)[0]?.query);
  expect([query.get("q"), query.get("filter"), query.get("sort")]).toEqual(["ubuntu", "state:running", "name"]);
});

test("the next page follows the cursor of the page before", async () => {
  const engine = startEngine();
  engine.listing((url) => (url.searchParams.get("cursor") === "c1" ? page(PAGE, 5, 105) : page(0, PAGE, 105, "c1")));
  const list = createListing(ALL);
  list.need(0);
  await settled();
  list.need(PAGE);
  await settled();
  const second = new URLSearchParams(reads(engine)[1]?.query);
  expect(second.get("cursor")).toBe("c1");
  expect(second.has("skip")).toBe(false);
  expect(list.at(PAGE + 4)?.id).toBe(`d${PAGE + 4}`);
});

test("AC3 a jump to row 5000 reads with skip 4950 and keeps the rows around it", async () => {
  const engine = startEngine();
  engine.listing(() => page(4950, PAGE, 10_000));
  const list = createListing(ALL);
  list.need(5000);
  await settled();
  const query = new URLSearchParams(reads(engine)[0]?.query);
  expect(query.get("skip")).toBe("4950");
  expect(query.has("cursor")).toBe(false);
  expect(BEFORE).toBe(50);
  expect(list.at(5000)?.id).toBe("d5000");
  expect(list.at(4950)?.id).toBe("d4950");
  expect(list.snapshot().total).toBe(10_000);
});

test("a row that is there or already asked for is not asked again", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, PAGE, 300));
  const list = createListing(ALL);
  list.need(0);
  list.need(1);
  await settled();
  list.need(10);
  list.need(PAGE + 10);
  list.need(PAGE + 11);
  await settled();
  expect(reads(engine).map((c) => new URLSearchParams(c.query).get("skip"))).toEqual([null, "60"]);
});

test("a list near the top never asks with a negative skip", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, PAGE, 300));
  createListing(ALL).need(20);
  await settled();
  expect(new URLSearchParams(reads(engine)[0]?.query).has("skip")).toBe(false);
});

test("the rows read are held by the store for live changes", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, 2, 2));
  createListing(ALL).need(0);
  await settled();
  expect(store.download("d1")?.name).toBe("file-d1");
});

test("a problem or no answer makes the list failed with a code, and a later need asks again", async () => {
  const engine = startEngine();
  engine.listing(() => replyProblem(422, "filter.invalid"));
  const list = createListing(ALL);
  list.need(0);
  await settled();
  expect(list.snapshot()).toMatchObject({ status: "failed", code: "filter.invalid" });
  engine.listing(() => {
    throw new TypeError("down");
  });
  list.need(0);
  await settled();
  expect(list.snapshot()).toMatchObject({ status: "failed", code: UNREACHABLE });
  engine.listing(() => new Response(null, { status: 204 }));
  list.need(0);
  await settled();
  expect(list.snapshot()).toMatchObject({ status: "failed", code: "answer.empty" });
  engine.listing(() => page(0, 1, 1));
  list.need(0);
  await settled();
  expect(list.snapshot()).toMatchObject({ status: "ready", code: "" });
});

test("a row is found by its id, and the loaded ids are listed", async () => {
  const engine = startEngine();
  engine.listing(() => page(20, 3, 100));
  const list = createListing(ALL);
  list.need(70);
  await settled();
  expect(list.indexOf("d21")).toBe(21);
  expect(list.indexOf("nobody")).toBeUndefined();
  expect(list.loaded()).toEqual(["d20", "d21", "d22"]);
});

test("a listener hears every change until it leaves", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, 1, 1));
  const list = createListing(ALL);
  const heard = vi.fn();
  const leave = list.watch(heard);
  list.need(0);
  await settled();
  expect(heard).toHaveBeenCalledTimes(1);
  leave();
  list.need(PAGE + 7);
  await settled();
  expect(heard).toHaveBeenCalledTimes(1);
});

function Probe(p: { query: ListQuery }) {
  const list = useDownloadList(p.query);
  return (
    <p data-testid="out">
      {list.status}:{list.total}:{list.at(0)?.id ?? "-"}
      <button onClick={list.reload}>reload</button>
    </p>
  );
}

test("the hook reads the first page and reads again when the query changes", async () => {
  const engine = startEngine();
  engine.listing((url) => page(url.searchParams.get("q") === "x" ? 7 : 0, 1, 1));
  const view = render(<Probe query={ALL} />);
  await waitFor(() => expect(screen.getByTestId("out").textContent).toContain("ready:1:d0"));
  view.rerender(<Probe query={{ ...ALL, q: "x" }} />);
  await waitFor(() => expect(screen.getByTestId("out").textContent).toContain("ready:1:d7"));
  expect(reads(engine)).toHaveLength(2);
});

test("the hook passes the limit of the query on to the read", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, 1, 1));
  render(<Probe query={{ ...ALL, limit: 8 }} />);
  await waitFor(() => expect(reads(engine)).toHaveLength(1));
  expect(new URLSearchParams(reads(engine)[0]?.query).get("limit")).toBe("8");
});

test("the hook reads again once the engine is back after it was away", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, 1, 1));
  render(<Probe query={ALL} />);
  await waitFor(() => expect(reads(engine)).toHaveLength(1));
  await waitFor(() => expect(screen.getByTestId("out").textContent).toContain("ready"));
  act(() => store.setConnection("engine_stopped"));
  expect(reads(engine)).toHaveLength(1);
  engine.listing(() => page(3, 1, 1));
  act(() => store.setConnection("open"));
  await waitFor(() => expect(screen.getByTestId("out").textContent).toContain("ready:1:d3"));
  expect(reads(engine)).toHaveLength(2);
});

test("reload reads the list again", async () => {
  const engine = startEngine();
  engine.listing(() => page(0, 1, 1));
  render(<Probe query={ALL} />);
  await waitFor(() => expect(reads(engine)).toHaveLength(1));
  await act(async () => screen.getByText("reload").click());
  await waitFor(() => expect(reads(engine)).toHaveLength(2));
});
