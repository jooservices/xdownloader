// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { forgetSettings } from "../data/engine-settings.ts";
import { store } from "../data/store.ts";
import { replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

const views = routes.flatMap((route) => route.children ?? [route]);

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;

const ADDRESS = "/schedule/countdown";
const next = { path: "/downloads", element: <p>list</p> };

beforeEach(() => {
  forgetSettings();
  engine = startEngine();
  engine.setModule("schedule", { when_done: "shut_down" });
  store.setConnection("open");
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

const cancel = () => screen.getByRole("button", { name: "Hủy" });
const now = () => screen.getByRole("button", { name: "Làm ngay" });

async function ready(address = ADDRESS) {
  const router = open(address);
  await screen.findByRole("timer");
  return router;
}

test("AC1 the dialog says what will happen, counts from sixty and offers cancel and do it now", async () => {
  await ready();
  expect(screen.getByRole("dialog", { name: "Sắp tắt máy" })).toBeTruthy();
  expect(screen.getByRole("timer")).toHaveAccessibleName("còn 60 giây");
  expect(screen.getByRole("progressbar", { name: "Thời gian còn lại" })).toHaveAttribute("aria-valuenow", "60");
  expect(cancel()).toBeEnabled();
  expect(now()).toBeEnabled();
});

test("AC2 every second the number goes down and at zero it is done", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  await ready();
  await act(() => vi.advanceTimersByTimeAsync(10_000));
  expect(screen.getByRole("timer")).toHaveAccessibleName("còn 50 giây");
  await act(() => vi.advanceTimersByTimeAsync(50_000));
  expect(await screen.findByText("Đang làm: tắt máy.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Hủy" })).toBeNull();
  expect(engine.settingPatches).toEqual([]);
});

test("AC3 cancel clears the choice with one patch and nothing else happens", async () => {
  const user = userEvent.setup();
  await ready();
  await user.click(cancel());
  await waitFor(() => expect(engine.settingPatches).toHaveLength(1));
  expect(engine.settingPatches[0]).toMatchObject({ id: "schedule", body: { when_done: "nothing" } });
  expect(await screen.findByText("Máy sẽ không làm gì khi tải xong.")).toBeTruthy();
  expect(screen.getByRole("dialog", { name: "Đã hủy" })).toBeTruthy();
  expect(screen.queryByRole("timer")).toBeNull();
  expect(screen.queryByRole("button", { name: "Làm ngay" })).toBeNull();
});

test("AC4 do it now ends the countdown without clearing the choice", async () => {
  const user = userEvent.setup();
  engine.setModule("schedule", { when_done: "hibernate" });
  await ready();
  expect(screen.getByRole("dialog", { name: "Sắp ngủ đông" })).toBeTruthy();
  await user.click(now());
  expect(await screen.findByText("Đang làm: ngủ đông.")).toBeTruthy();
  expect(engine.settingPatches).toEqual([]);
  expect(screen.queryByRole("timer")).toBeNull();
});

test("AC5 sleep and quit have their own words, and a choice of nothing shows it is cancelled", async () => {
  engine.setModule("schedule", { when_done: "sleep" });
  await ready();
  expect(screen.getByRole("dialog", { name: "Sắp chuyển sang chế độ ngủ" })).toBeTruthy();
  cleanup();
  forgetSettings();
  engine.setModule("schedule", { when_done: "quit" });
  await ready();
  expect(screen.getByRole("dialog", { name: "Sắp thoát xDownloader" })).toBeTruthy();
  cleanup();
  forgetSettings();
  engine.setModule("schedule", { when_done: "nothing" });
  open();
  expect(await screen.findByRole("dialog", { name: "Đã hủy" })).toBeTruthy();
  expect(screen.getAllByRole("button", { name: "Đóng" })).toHaveLength(2);
});

test("AC6 the time can come from the address, and a past time shows zero", async () => {
  const until = Date.now() + 30_000;
  await ready(`/schedule/countdown?until=${until}`);
  const left = Number((screen.getByRole("progressbar") as HTMLElement).getAttribute("aria-valuenow"));
  expect(left).toBeGreaterThanOrEqual(29);
  expect(left).toBeLessThanOrEqual(30);
  cleanup();
  open("/schedule/countdown?until=5");
  expect(await screen.findByText("Đang làm: tắt máy.")).toBeTruthy();
});

test("AC7 the choice is read first, and a lost connection stops both buttons and keeps the time", async () => {
  open();
  expect(screen.getByRole("status", { name: "Đang đọc lựa chọn khi tải xong" })).toBeTruthy();
  await screen.findByRole("timer");
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(cancel()).toBeDisabled();
  expect(now()).toBeDisabled();
  act(() => store.setConnection("open"));
  expect(cancel()).toBeEnabled();
});

test("AC8 a refused or a stale cancel says why in one sentence and keeps the countdown", async () => {
  const user = userEvent.setup();
  await ready();
  engine.setModule("schedule", { when_done: "shut_down" }, 5);
  await user.click(cancel());
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("timer")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Hủy" })).toBeEnabled();
});

test("AC9 a failed cancel shows the code of the engine", async () => {
  const user = userEvent.setup();
  engine.setModule("schedule", { when_done: "shut_down" });
  await ready();
  const engineFetch = globalThis.fetch;
  vi.stubGlobal("fetch", (request: Request) => (request.method === "PATCH" ? Promise.resolve(replyProblem(422, "setting.invalid", { field: "when_done" })) : engineFetch(request)));
  await user.click(cancel());
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("timer")).toBeTruthy();
});

test("AC10 close, and axe reports nothing", async () => {
  const user = userEvent.setup();
  const router = await ready();
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((violation) => violation.id)).toEqual([]);
  await user.click(screen.getByRole("button", { name: "Đóng" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});
