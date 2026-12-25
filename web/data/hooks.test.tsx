import { act, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { useChange, useChanges, useConnection, useCredentials, useDownload, useLanes, useProgress } from "./hooks.ts";
import { store } from "./store.ts";
import { download, progress, startEngine } from "./testkit.ts";

const worker = { onmessage: null as ((e: { data: unknown }) => void) | null, postMessage: vi.fn(), start: vi.fn() };
vi.stubGlobal("SharedWorker", class { port = worker; });

afterEach(() => void vi.clearAllMocks());

function Name(p: { id: string; seen: string[] }) {
  const d = useDownload(p.id);
  p.seen.push(`name:${d?.name}`);
  return <p>{d?.name ?? "none"}</p>;
}

function Done(p: { id: string; seen: string[] }) {
  const v = useProgress(p.id);
  p.seen.push(`done:${v?.done}`);
  return <p data-testid={`p-${p.id}`}>{v?.done ?? "-"}</p>;
}

function Link() {
  const c = useConnection();
  return <button onClick={c.retry}>{c.state}</button>;
}

test("useDownload reads a download it does not have and follows changes", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 1, { name: "one" }));
  const seen: string[] = [];
  render(<Name id="a" seen={seen} />);
  expect(await screen.findByText("one")).toBeTruthy();
  engine.downloads.set("a", download("a", 2, { name: "two" }));
  await act(() => store.apply({ kind: "changed", id: "a", revision: 2 }));
  expect(await screen.findByText("two")).toBeTruthy();
});

test("useProgress renders only the component that asks", async () => {
  startEngine();
  const one: string[] = [];
  const two: string[] = [];
  render(
    <>
      <Done id="x" seen={one} />
      <Done id="y" seen={two} />
    </>,
  );
  const before = [one.length, two.length];
  act(() => store.setProgress([progress("x", 10)]));
  expect(screen.getByTestId("p-x").textContent).toBe("10");
  expect(screen.getByTestId("p-y").textContent).toBe("-");
  expect([one.length - before[0]!, two.length - before[1]!]).toEqual([1, 0]);
});

test("useConnection gives the state and a retry that asks the feed", async () => {
  startEngine();
  render(<Link />);
  expect(screen.getByRole("button").textContent).toBe("open");
  act(() => store.setConnection("engine_stopped"));
  expect(screen.getByRole("button").textContent).toBe("engine_stopped");
  act(() => screen.getByRole("button").click());
  expect(worker.postMessage).toHaveBeenCalledWith({ t: "retry" });
});

function Tools(p: { id: string }) {
  const change = useChange(p.id);
  const lanes = useLanes();
  const credentials = useCredentials();
  return (
    <button onClick={() => void change({ note: "n" })}>
      {lanes.length}-{credentials.length}
    </button>
  );
}

test("useChange saves through the store; useLanes and useCredentials read the lists", async () => {
  const engine = startEngine();
  engine.downloads.set("t", download("t", 2));
  engine.lists.lanes = [{ id: "l" }];
  await store.ensure("t");
  render(<Tools id="t" />);
  const button = await screen.findByText("1-0");
  await act(async () => button.click());
  expect(engine.patches[0]?.ifMatch).toBe('"2"');
});

function Many() {
  const change = useChanges();
  return <button onClick={() => void change("m", { desired_state: "paused" })}>pause</button>;
}

test("useChanges saves a change of any id through the store", async () => {
  const engine = startEngine();
  engine.downloads.set("m", download("m", 4));
  await store.ensure("m");
  render(<Many />);
  await act(async () => screen.getByText("pause").click());
  expect(engine.patches[0]).toMatchObject({ id: "m", ifMatch: '"4"', body: { desired_state: "paused" } });
});
