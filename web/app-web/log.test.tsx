// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { download, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

// The view alone; the frame around it has its own tests.
const views = routes.flatMap((route) => route.children ?? [route]);

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;

const at = (second: number) => new Date(2026, 0, 1, 20, 14, second).toISOString();
const expired = { code: "source.link_expired", values: {} };

function failed(extra: Record<string, unknown> = {}) {
  return download("a", 1, { state: "failed", failure: expired, hold: null, url: "https://x.test/old", page_url: "https://x.test/page", ...extra });
}

beforeEach(() => {
  engine = startEngine();
  engine.downloads.set("a", failed());
  engine.logs.set("a", [
    [
      { at: at(2), count: 1, code: "made.up", values: {} },
      { at: at(3), count: 3, code: "source.link_expired", values: {} },
    ],
  ]);
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  void store.apply({ kind: "removed", id: "a" });
});

function open() {
  render(
    <Providers>
      <RouterProvider router={createMemoryRouter(views, { initialEntries: ["/downloads/a/log"] })} />
    </Providers>,
  );
}

const relink = () => screen.findByRole("button", { name: "Mở trang và lấy link mới" });
const paste = () => screen.getByRole("button", { name: "Dán link mới" });
const save = () => within(screen.getByRole("dialog")).getByRole("button", { name: "Lưu" });
const field = () => within(screen.getByRole("dialog")).getByRole("textbox", { name: "Link" });

async function pasting(link: string) {
  const user = userEvent.setup();
  await relink();
  await user.click(paste());
  await user.type(await screen.findByRole("textbox", { name: "Link" }), link);
  return user;
}

test("AC1 the tab shows the error of the catalogue, then the log with its words and order", async () => {
  open();
  await relink();
  expect(screen.getByRole("link", { name: "Nhật ký và lỗi" })).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Link đã hết hạn" })).toBeTruthy();
  expect(screen.getByText(/Link này chỉ dùng được một thời gian/)).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Nhật ký" })).toBeTruthy();
  const rows = (await screen.findAllByRole("row")).map((row) => row.textContent);
  expect(rows).toEqual(["LúcChuyện gì", "20:14:02made.up", "20:14:03Link đã hết hạn ×3"]);
  expect(screen.getByText("made.up").className).toContain("tag-plain");
  expect(screen.getByText("Link đã hết hạn ×3").className).toContain("tag-bad");
  expect(screen.queryByRole("button", { name: "Tạo gói báo lỗi" })).toBeNull();
});

test("AC1 while it is read, grey boxes stand where the panels will be", () => {
  open();
  expect(screen.getByRole("status", { name: "Đang tải nhật ký" })).toBeTruthy();
});

test("AC1 a download without an error and without a log shows the empty panel alone", async () => {
  engine.downloads.set("a", download("a", 1, { failure: null, hold: null }));
  engine.logs.delete("a");
  open();
  expect(await screen.findByRole("heading", { name: "Nhật ký" })).toBeTruthy();
  expect(screen.queryByRole("row")).toBeNull();
  expect(screen.queryByRole("button", { name: "Dán link mới" })).toBeNull();
});

test("AC1 what holds a download is explained too, without link actions", async () => {
  engine.downloads.set("a", download("a", 1, { failure: null, hold: { code: "vpn.down", values: {} } }));
  open();
  await screen.findByRole("heading", { name: "Nhật ký" });
  expect(screen.getAllByRole("heading", { level: 2 })).toHaveLength(2);
  expect(screen.queryByRole("button", { name: "Dán link mới" })).toBeNull();
});

test("AC2 the main button opens the page of an expired link", async () => {
  const opened = vi.spyOn(window, "open").mockReturnValue(null);
  open();
  await userEvent.click(await relink());
  expect(opened).toHaveBeenCalledWith("https://x.test/page", "_blank", "noopener");
});

test("AC2 without a page, pasting is the only way", async () => {
  engine.downloads.set("a", failed({ page_url: null }));
  open();
  expect(await screen.findByRole("button", { name: "Dán link mới" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Mở trang và lấy link mới" })).toBeNull();
});

test("AC2 a new link is sent with PATCH and the dialog closes", async () => {
  open();
  const user = await pasting("  https://x.test/new ");
  await user.click(save());
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(engine.patches).toEqual([{ id: "a", ifMatch: '"1"', body: { url: "https://x.test/new" } }]);
});

test("AC2 cancel sends nothing, and an empty link cannot be saved", async () => {
  open();
  const user = await pasting("   ");
  expect(save()).toHaveProperty("disabled", true);
  await user.click(screen.getByRole("button", { name: "Hủy" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(engine.patches).toEqual([]);
});

test.each([
  [412, "Dữ liệu đã cũ"],
  [409, "Lỗi chưa rõ"],
])("AC2 an answer %i keeps the dialog and the link and says why", async (status, title) => {
  open();
  const user = await pasting("https://x.test/new");
  engine.patchAnswers.push(status);
  await user.click(save());
  expect(await within(screen.getByRole("dialog")).findByRole("alert")).toBeTruthy();
  expect(within(screen.getByRole("dialog")).getByRole("heading", { level: 2, name: new RegExp(title) })).toBeTruthy();
  expect(field()).toHaveProperty("value", "https://x.test/new");
});

test("AC3 without the engine the view says so, the action is off and the typed link stays", async () => {
  open();
  await pasting("https://x.test/typed");
  act(() => store.setConnection("engine_stopped"));
  expect(save()).toHaveProperty("disabled", true);
  expect(field()).toHaveProperty("value", "https://x.test/typed");
  expect(screen.getByText("Phần đang nhập được giữ lại. Trang này tự nối lại sau 5 giây.")).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Nhật ký", hidden: true })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Nối lại ngay", hidden: true }));
});

test("AC4 every action is reached with Tab in reading order and axe finds nothing", async () => {
  const user = userEvent.setup();
  open();
  const main = await relink();
  await screen.findAllByRole("row");
  main.focus();
  await user.tab();
  expect(document.activeElement).toBe(paste());
  await user.keyboard("{Enter}");
  expect(await screen.findByRole("dialog")).toBeTruthy();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const found = await axe.run(document.body, { rules: { "color-contrast": { enabled: false }, region: { enabled: false } } });
  expect(found.violations).toEqual([]);
});
