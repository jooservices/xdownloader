// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { download, operation, replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

const views = routes.flatMap((route) => route.children ?? [route]);

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;

const ADDRESS = "/downloads/remove?ids=rm1,rm2,rm3";
const next = { path: "/downloads", element: <p>list</p> };

function problem(code: string, values: Record<string, string> = {}) {
  return { type: "about:blank", status: 403, code, values, request_id: "r" };
}

function result(id: string, code: string | null, values?: Record<string, string>) {
  return { id, ok: code === null, problem: code === null ? null : problem(code, values) };
}

function put(id: string, size: number | null) {
  store.seed([download(id, 1, { size, name: `file-${id}` })]);
}

beforeEach(() => {
  engine = startEngine();
  store.setConnection("open");
  put("rm1", 1_000_000_000);
  put("rm2", 200_000_000);
  put("rm3", null);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function open(address = ADDRESS) {
  const router = createMemoryRouter([next, ...views], { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const box = () => screen.getByRole("checkbox", { name: /Chuyển cả file vào thùng rác/ });
const confirm = () => screen.getByRole("button", { name: "Xóa khỏi danh sách" });

async function ready(address = ADDRESS) {
  const router = open(address);
  await screen.findByRole("checkbox", { name: /1,2 GB/ });
  await waitFor(() => expect(document.querySelector("[data-ready]")).toBeTruthy());
  return router;
}

test("AC1 the dialog shows the question, the unmarked box and the two actions", async () => {
  await ready();
  expect(screen.getByRole("dialog", { name: "Xóa 3 mục?" })).toBeTruthy();
  expect(box()).not.toBeChecked();
  expect(screen.getByText("File trên ổ đĩa vẫn còn.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Hủy" })).toBeEnabled();
  expect(confirm()).toBeEnabled();
  expect(screen.queryByRole("button", { name: "Xóa cả file" })).toBeNull();
});

test("AC2 three items keep their files unless the box is marked", async () => {
  const user = userEvent.setup();
  await ready();
  expect(box()).not.toBeChecked();
  await user.click(confirm());
  await waitFor(() => expect(engine.operations).toHaveLength(1));
  expect(engine.operations[0]).toEqual({ action: "remove", ids: ["rm1", "rm2", "rm3"], files: "keep" });
  expect(store.download("rm1")?.size).toBe(1_000_000_000);
  expect(await screen.findByText("Đã xóa 3 mục")).toBeTruthy();
  cleanup();
  await ready();
  await user.click(box());
  expect(box()).toBeChecked();
  expect(screen.getByText("Lấy lại được từ thùng rác của máy NAS.")).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Xóa cả file" }));
  await waitFor(() => expect(engine.operations).toHaveLength(2));
  expect(engine.operations[1]).toMatchObject({ action: "remove", files: "trash", ids: ["rm1", "rm2", "rm3"] });
});

test("AC3 two results without a bin ask again and delete only those two", async () => {
  const user = userEvent.setup();
  engine.operating((body) => replyJson(operation(body, {
    id: "op_9",
    undo_until: null,
    results: [result("rm1", null), result("rm2", "trash.unavailable"), result("rm3", "trash.unavailable")],
  }), 202));
  await ready();
  await user.click(box());
  await user.click(screen.getByRole("button", { name: "Xóa cả file" }));
  expect(await screen.findByRole("dialog", { name: "Ổ này không có thùng rác. Xóa vĩnh viễn?" })).toBeTruthy();
  expect(screen.getByText("Không có thùng rác")).toBeTruthy();
  expect(screen.getByText("Đã xóa 1 mục")).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Xóa vĩnh viễn" }));
  await waitFor(() => expect(engine.operations).toHaveLength(2));
  expect(engine.operations[1]).toEqual({ action: "remove", ids: ["rm2", "rm3"], files: "delete" });
});

test("AC4 Hoàn tác within the five seconds sends the reversal, then the button is gone", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  const until = new Date(Date.now() + 5_000).toISOString();
  engine.operating((body) => replyJson(operation(body, { id: "op_9", undo_until: until }), 202));
  open();
  await user.click(await screen.findByRole("button", { name: "Xóa khỏi danh sách" }));
  expect(await screen.findByRole("button", { name: "Hoàn tác" })).toBeTruthy();
  await act(() => vi.advanceTimersByTimeAsync(3_000));
  await user.click(screen.getByRole("button", { name: "Hoàn tác" }));
  await waitFor(() => expect(engine.reversals).toEqual(["op_9"]));
  expect(await screen.findByText("Đã hoàn tác")).toBeTruthy();
  await act(() => vi.advanceTimersByTimeAsync(2_000));
  expect(screen.queryByRole("button", { name: "Hoàn tác" })).toBeNull();
});

test("the undo button leaves on its own when the five seconds pass, and a past time never shows it", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  const until = new Date(Date.now() + 5_000).toISOString();
  engine.operating((body) => replyJson(operation(body, { id: "op_9", undo_until: until }), 202));
  open();
  await user.click(await screen.findByRole("button", { name: "Xóa khỏi danh sách" }));
  expect(await screen.findByRole("button", { name: "Hoàn tác" })).toBeTruthy();
  await act(() => vi.advanceTimersByTimeAsync(4_000));
  expect(screen.getByRole("button", { name: "Hoàn tác" })).toBeTruthy();
  await act(() => vi.advanceTimersByTimeAsync(1_000));
  expect(screen.queryByRole("button", { name: "Hoàn tác" })).toBeNull();
  expect(screen.getByText("Đã xóa 3 mục")).toBeTruthy();
});

test("a removal whose undo time is already past does not offer Hoàn tác", async () => {
  const user = userEvent.setup();
  engine.operating((body) => replyJson(operation(body, { undo_until: new Date(Date.now() - 1_000).toISOString() }), 202));
  open();
  await user.click(await screen.findByRole("button", { name: "Xóa khỏi danh sách" }));
  expect(await screen.findByText("Đã xóa 3 mục")).toBeTruthy();
  await waitFor(() => expect(screen.queryByRole("button", { name: "Hoàn tác" })).toBeNull());
});

test("AC5 a lost connection shows the frame message, stops the actions and keeps the mark", async () => {
  const user = userEvent.setup();
  await ready();
  await user.click(box());
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByText(/Những gì bạn nhập vẫn còn/)).toBeTruthy();
  expect(box()).toBeDisabled();
  expect(box()).toBeChecked();
  expect(screen.getByRole("button", { name: "Hủy" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Xóa cả file" })).toBeDisabled();
  act(() => store.setConnection("open"));
  expect(screen.queryByText("Mất kết nối")).toBeNull();
  expect(box()).toBeEnabled();
  expect(box()).toBeChecked();
  expect(screen.getByRole("button", { name: "Xóa cả file" })).toBeEnabled();
});

test("AC6 a keyboard reaches every control in order and axe reports nothing", async () => {
  const user = userEvent.setup();
  await ready();
  const seen: string[] = [];
  const note = () => {
    const now = document.activeElement as HTMLInputElement;
    seen.push(now.getAttribute("aria-label") ?? now.labels?.[0]?.textContent ?? now.textContent ?? "");
  };
  note();
  for (let step = 0; step < 6; step += 1) {
    await user.tab();
    note();
  }
  const order = ["Chuyển cả file", "Hủy", "Xóa khỏi danh sách"];
  let from = 0;
  const at = order.map((name) => (from = seen.findIndex((text, index) => index >= from && text.includes(name))));
  expect(at.every((index) => index >= 0)).toBe(true);
  expect(at).toEqual([...at].sort((a, b) => a - b));
  for (let step = 0; step < 6 && document.activeElement !== confirm(); step += 1) {
    await user.tab();
  }
  expect(confirm()).toHaveFocus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(engine.operations[0]).toMatchObject({ files: "keep" }));
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((violation) => violation.id)).toEqual([]);
});

test("closing, cancelling and a second ask that is declined", async () => {
  const user = userEvent.setup();
  const router = await ready();
  await user.click(screen.getByRole("button", { name: "Đóng" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  cleanup();
  const again = await ready();
  await user.click(screen.getByRole("button", { name: "Hủy" }));
  await waitFor(() => expect(again.state.location.pathname).toBe("/downloads"));
  cleanup();
  engine.operating((body) => replyJson(operation(body, {
    undo_until: null,
    results: [result("rm1", "trash.unavailable"), result("rm2", "trash.unavailable"), result("rm3", "trash.unavailable")],
  }), 202));
  await ready();
  await user.click(box());
  await user.click(screen.getByRole("button", { name: "Xóa cả file" }));
  expect(await screen.findByRole("button", { name: "Xóa vĩnh viễn" })).toBeTruthy();
  act(() => store.setConnection("engine_stopped"));
  expect(screen.getByRole("button", { name: "Xóa vĩnh viễn" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Hủy" })).toBeDisabled();
  act(() => store.setConnection("open"));
  await user.click(screen.getByRole("button", { name: "Hủy" }));
  expect(await screen.findByRole("dialog", { name: "Xóa 3 mục?" })).toBeTruthy();
  expect(box()).toBeChecked();
  expect(engine.operations).toHaveLength(1);
});

test("engine.not_ready stays on the dialog with the box as it was", async () => {
  const user = userEvent.setup();
  engine.operating((body) => replyJson(operation(body, {
    undo_until: null,
    results: ["rm1", "rm2", "rm3"].map((id) => result(id, "gate.denied", { code: "engine.not_ready" })),
  }), 202));
  await ready();
  await user.click(box());
  await user.click(screen.getByRole("button", { name: "Xóa cả file" }));
  expect(await screen.findByText("xDownloader chưa sẵn sàng")).toBeTruthy();
  expect(screen.getByText(/Phần files của xDownloader/)).toBeTruthy();
  expect(box()).toBeChecked();
  expect(screen.queryByText(/Đã xóa/)).toBeNull();
  expect(screen.queryByRole("button", { name: "Xóa vĩnh viễn" })).toBeNull();
  expect(screen.getByRole("dialog", { name: "Xóa 3 mục?" })).toBeTruthy();
});

test("a stopped engine, a full disk and a missing download do not claim success", async () => {
  const user = userEvent.setup();
  engine.operating(() => {
    throw new TypeError("no answer");
  });
  await ready();
  await user.click(confirm());
  expect(await screen.findByText("Lỗi chưa rõ")).toBeTruthy();
  expect(screen.getByText(/engine\.unreachable/)).toBeTruthy();
  expect(box()).not.toBeChecked();
  cleanup();
  engine.operating((body) => replyJson(operation(body, {
    undo_until: null,
    results: [result("rm1", "disk.full"), result("rm2", "disk.full"), result("rm3", "disk.full")],
  }), 202));
  await ready();
  await user.click(confirm());
  expect(await screen.findByText("Đĩa đã đầy")).toBeTruthy();
  expect(screen.queryByText(/Đã xóa/)).toBeNull();
  cleanup();
  engine.operating((body) => replyJson(operation(body, {
    undo_until: null,
    results: [result("rm1", "download.missing"), result("rm2", "download.missing"), result("rm3", "download.missing")],
  }), 202));
  await ready();
  const before = engine.operations.length;
  await user.click(confirm());
  await waitFor(() => expect(engine.operations).toHaveLength(before + 1));
  expect(screen.queryByText(/Đã xóa/)).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(confirm()).toBeEnabled();
});

test("a whole refusal uses the catalogue and a failed undo keeps the button", async () => {
  const user = userEvent.setup();
  engine.operating(() => replyProblem(403, "engine.not_ready"));
  await ready();
  await user.click(confirm());
  expect(await screen.findByText("xDownloader chưa sẵn sàng")).toBeTruthy();
  expect(screen.getByText(/Phần files của xDownloader/)).toBeTruthy();
  cleanup();
  engine.operating((body) => replyJson(operation(body, { id: "op_4", undo_until: new Date(Date.now() + 60_000).toISOString() }), 202));
  engine.reversing(() => replyProblem(409, "operation.final"));
  await ready();
  await user.click(confirm());
  await user.click(await screen.findByRole("button", { name: "Hoàn tác" }));
  expect(await screen.findByText("Thao tác đã kết thúc")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Hoàn tác" })).toBeEnabled();
  expect(screen.getByText("Đã xóa 3 mục")).toBeTruthy();
});

test("one item, an empty query, a filter and ids that win", async () => {
  const user = userEvent.setup();
  put("only", 500);
  open("/downloads/remove?ids=only");
  expect(await screen.findByRole("dialog", { name: "Xóa 1 mục?" })).toBeTruthy();
  expect(await screen.findByRole("checkbox", { name: /500 B/ })).toBeTruthy();
  cleanup();
  open("/downloads/remove");
  expect(await screen.findByRole("dialog", { name: "Xóa 0 mục?" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Xóa khỏi danh sách" })).toBeDisabled();
  expect(document.querySelector("[data-ready]")).toBeTruthy();
  cleanup();
  open("/downloads/remove?filter=%20state%3Apaused%20&count=4");
  expect(await screen.findByRole("dialog", { name: "Xóa 4 mục?" })).toBeTruthy();
  expect(screen.getByRole("checkbox", { name: /chưa rõ dung lượng/ })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Xóa khỏi danh sách" }));
  await waitFor(() => expect(engine.operations[0]).toEqual({ action: "remove", filter: "state:paused", files: "keep" }));
  cleanup();
  open("/downloads/remove?ids=only&filter=state:paused&count=9");
  await screen.findByRole("dialog", { name: "Xóa 1 mục?" });
  await user.click(await screen.findByRole("button", { name: "Xóa khỏi danh sách" }));
  await waitFor(() => expect(engine.operations.at(-1)).toEqual({ action: "remove", ids: ["only"], files: "keep" }));
});

test("a file the engine does not know leaves the size unknown and the dialog not ready", async () => {
  open("/downloads/remove?ids=gone");
  expect(await screen.findByRole("checkbox", { name: /chưa rõ dung lượng/ })).toBeTruthy();
  await waitFor(() => expect(engine.calls.some((call) => call.path === "/api/v1/downloads/gone")).toBe(true));
  expect(document.querySelector("[data-ready]")).toBeNull();
});

test("the confirm button waits out the request that is already running", async () => {
  const user = userEvent.setup();
  let release: (value: Response) => void = () => undefined;
  engine.operating((body) => new Promise((resolve) => {
    release = resolve;
  }) as Promise<Response>);
  await ready();
  const pending = user.click(confirm());
  await waitFor(() => expect(engine.operations).toHaveLength(1));
  expect(confirm()).toBeDisabled();
  release(replyJson(operation({ ids: ["rm1", "rm2", "rm3"] }, { id: "op_wait" }), 202));
  await pending;
  expect(await screen.findByText("Đã xóa 3 mục")).toBeTruthy();
});

test("permanent delete that the engine refuses stays on the second ask", async () => {
  const user = userEvent.setup();
  const answers = [
    operation({ ids: ["rm1"] }, { undo_until: null, results: [result("rm1", "trash.unavailable")] }),
    operation({ ids: ["rm1"] }, { undo_until: null, results: [result("rm1", "gate.denied", { code: "engine.not_ready" })] }),
  ];
  engine.operating(() => replyJson(answers.shift(), 202));
  put("rm1", 10);
  open("/downloads/remove?ids=rm1");
  await user.click(await screen.findByRole("button", { name: "Xóa khỏi danh sách" }));
  await user.click(await screen.findByRole("button", { name: "Xóa vĩnh viễn" }));
  expect(await screen.findByText("xDownloader chưa sẵn sàng")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Xóa vĩnh viễn" })).toBeEnabled();
  expect(screen.getByRole("dialog", { name: "Ổ này không có thùng rác. Xóa vĩnh viễn?" })).toBeTruthy();
});

test("leaving the dialog clears the undo timer", async () => {
  const user = userEvent.setup();
  engine.operating((body) => replyJson(operation(body, { undo_until: new Date(Date.now() + 60_000).toISOString() }), 202));
  const router = await ready();
  await user.click(confirm());
  expect(await screen.findByRole("button", { name: "Hoàn tác" })).toBeTruthy();
  act(() => store.setConnection("engine_stopped"));
  expect(screen.getByRole("button", { name: "Hoàn tác" })).toBeDisabled();
  act(() => store.setConnection("open"));
  await user.click(screen.getByRole("button", { name: "Đóng" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("everything is removed with all=1 and the count, and sends an empty filter", async () => {
  const user = userEvent.setup();
  open("/downloads/remove?all=1&count=12");
  expect(await screen.findByRole("dialog", { name: "Xóa 12 mục?" })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Xóa khỏi danh sách" }));
  await waitFor(() => expect(engine.operations[0]).toEqual({ action: "remove", filter: "", files: "keep" }));
});

test("AC1 Xóa in the menu of a download opens the V28 dialog with that download", async () => {
  const user = userEvent.setup();
  const router = open("/downloads/rm1/menu");
  await user.click(await screen.findByRole("menuitem", { name: "Xóa" }));
  expect(router.state.location.pathname + router.state.location.search).toBe("/downloads/remove?ids=rm1");
  expect(await screen.findByRole("dialog", { name: "Xóa 1 mục?" })).toBeTruthy();
  expect(engine.operations).toEqual([]);
});

test("AC2 the old RemoveDialog and its undo notice are gone from every view", async () => {
  const modules = import.meta.glob("../views/**/*.tsx", { eager: true }) as Record<string, Record<string, unknown>>;
  const names = Object.values(modules).flatMap((module) => Object.keys(module));
  expect(names.length).toBeGreaterThan(20);
  expect(names).not.toContain("RemoveDialog");
  expect(names).not.toContain("UndoNotice");
  expect(Object.keys(modules).some((path) => path.endsWith("RemoveDialog.tsx"))).toBe(false);
});
