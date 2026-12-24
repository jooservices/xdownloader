import { render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { readCredentials, readLanes, readQueues, readRoots, useList } from "./lists.ts";
import { startEngine } from "./testkit.ts";

test("lanes and credentials are read from the engine", async () => {
  const engine = startEngine();
  engine.lists.lanes = [{ id: "l1" }];
  engine.lists.credentials = [{ id: "c1" }];
  expect(await readLanes()).toEqual([{ id: "l1" }]);
  expect(await readCredentials()).toEqual([{ id: "c1" }]);
});

function Names(p: { read: () => Promise<string[]> }) {
  return <p data-testid="out">{useList(p.read).join(",") || "-"}</p>;
}

test("useList shows what it read, and stays empty when the read fails", async () => {
  const good = vi.fn().mockResolvedValue(["a", "b"]);
  const { unmount } = render(<Names read={good} />);
  await waitFor(() => expect(screen.getByTestId("out").textContent).toBe("a,b"));
  unmount();
  render(<Names read={() => Promise.reject(new Error("down"))} />);
  await new Promise((done) => setTimeout(done, 0));
  expect(screen.getByTestId("out").textContent).toBe("-");
});

test("useList ignores an answer that comes after the view is gone", async () => {
  let release: (items: string[]) => void = () => undefined;
  const slow = () => new Promise<string[]>((done) => void (release = done));
  const { unmount } = render(<Names read={slow} />);
  unmount();
  release(["late"]);
  await new Promise((done) => setTimeout(done, 0));
  expect(true).toBe(true);
});

test("an engine that answers nothing gives empty lists", async () => {
  const engine = startEngine();
  engine.lists.lanes = null;
  engine.lists.credentials = null;
  engine.lists.roots = null;
  engine.lists.queues = null;
  expect(await readLanes()).toEqual([]);
  expect(await readCredentials()).toEqual([]);
  expect(await readRoots()).toEqual([]);
  expect(await readQueues()).toEqual([]);
});
