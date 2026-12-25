import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { createQueue, putQueueOrder, removeQueue, useQueueBoard } from "./queues.ts";
import { queue, startQueueEngine } from "./queue-testkit.ts";
import { store } from "./store.ts";

vi.mock("./events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));

afterEach(() => {
  cleanup();
  store.setConnection("open");
});

function Probe() {
  const board = useQueueBoard();
  return (
    <button onClick={board.reload}>
      {board.status}:{board.queues.map((one) => one.id).join(",")}
    </button>
  );
}

test("the board reads the queues once the connection is open and again on reload", async () => {
  const fake = startQueueEngine([queue("main")]);
  render(<Probe />);
  expect(screen.getByRole("button").textContent).toBe("loading:");
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("ready:main"));
  fake.queues.push(queue("q_2"));
  act(() => screen.getByRole("button").click());
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("ready:main,q_2"));
});

test("the board waits while the connection is not open and reads when it is back", async () => {
  startQueueEngine([queue("main")]);
  store.setConnection("offline");
  render(<Probe />);
  expect(screen.getByRole("button").textContent).toBe("loading:");
  act(() => store.setConnection("open"));
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("ready:main"));
});

test("a board that cannot read says failed and keeps the queues it had", async () => {
  startQueueEngine([queue("main")]);
  render(<Probe />);
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("ready:main"));
  vi.stubGlobal("fetch", () => Promise.reject(new TypeError("no answer")));
  act(() => screen.getByRole("button").click());
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("failed:main"));
});

test("a board that is gone before the answer does not write", async () => {
  startQueueEngine([queue("main")]);
  const view = render(<Probe />);
  view.unmount();
  await Promise.resolve();
  expect(view.container.textContent).toBe("");
});

test("a board that is gone before a failed answer does not write either", async () => {
  vi.stubGlobal("fetch", () => Promise.reject(new TypeError("no answer")));
  const view = render(<Probe />);
  view.unmount();
  await Promise.resolve();
  expect(view.container.textContent).toBe("");
});

test("createQueue, removeQueue and putQueueOrder are saved, and each carries what the engine needs", async () => {
  const fake = startQueueEngine([queue("main", { revision: 6 }), queue("q_9")], { main: [] });
  expect(await createQueue({ name: "N", files_at_once: 1, per_site: null, bytes_per_sec: null, paused: false })).toEqual({ kind: "saved" });
  expect(await removeQueue("q_9")).toEqual({ kind: "saved" });
  expect(await putQueueOrder(queue("main", { revision: 6 }), [])).toEqual({ kind: "saved" });
  expect(fake.sent.map((one) => [one.method, one.path, one.ifMatch])).toEqual([
    ["POST", "/api/v1/queues", null],
    ["DELETE", "/api/v1/queues/q_9", null],
    ["PUT", "/api/v1/queues/main/order", '"6"'],
  ]);
});

test("an old revision is a conflict, another refusal is its code, no answer is engine.unreachable", async () => {
  const fake = startQueueEngine([queue("main")]);
  fake.refusals.push(412, 422);
  expect(await putQueueOrder(queue("main"), [])).toEqual({ kind: "conflict" });
  expect(await removeQueue("main")).toEqual({ kind: "failed", code: "queue.invalid" });
  vi.stubGlobal("fetch", () => Promise.reject(new TypeError("no answer")));
  expect(await removeQueue("main")).toEqual({ kind: "failed", code: "engine.unreachable" });
});

test("an answer that is neither a success nor a Problem is a failure", async () => {
  startQueueEngine([queue("main")]);
  vi.stubGlobal("fetch", () => Promise.resolve(new Response("nope", { status: 500 })));
  expect(await removeQueue("main")).toEqual({ kind: "failed", code: "answer.empty" });
});
