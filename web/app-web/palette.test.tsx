// @vitest-environment happy-dom
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { download, replyJson, replyProblem, stubRequest } from "../data/testkit.ts";
import { setListSelection } from "../views/downloads/useSelection.ts";
import { fold } from "../views/settings/search-model.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

const views = routes.flatMap((route) => route.children ?? [route]);

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

const FILES: [string, string][] = [
  ["ubuntu-24.04.3-desktop-amd64.iso", "releases.ubuntu.com"],
  ["Big Buck Bunny 2160p 60fps.mp4", "download.blender.org"],
  ["blender-5.0.1-windows-x64.msi", "mirror.clarkson.edu"],
  ["Ảnh cưới Đà Lạt – bản gốc (phần 2).zip", "drive.google.com"],
  ["vlc-3.0.21-win64.exe", "get.videolan.org"],
  ["Bài giảng Giải tích 1 – Tuần 07.mp4", "lms.hust.edu.vn"],
  ["a-seventh.bin", "seven.example"],
  ["b-eighth.bin", "eight.example"],
  ["c-ninth.bin", "nine.example"],
];

type Seen = { method: string; path: string; query: string; body: unknown };
let seen: Seen[];
let running: number;
let mode: string;
let failOperation: boolean;

const rows = () => FILES.map(([name, site], at) => download(`dl_${at}`, 1, { name, site }));

function reply(path: string, method: string, query: URLSearchParams, body: Record<string, unknown> | undefined): Response {
  if (path === "/api/v1/downloads" && method === "GET") {
    const q = fold(query.get("q") ?? "");
    const found = rows().filter((row) => fold(row.name).includes(q)).slice(0, Number(query.get("limit")));
    return replyJson({ items: found, next: null, total: found.length });
  }
  if (path === "/api/v1/summary") {
    return replyJson({ counts: { all: 9, running, queued: 0, paused: 0, completed: 0, attention: 0 }, bytes_per_sec: 0 });
  }
  if (path === "/api/v1/me/preferences") {
    if (method === "PATCH") mode = String((body as { mode: string }).mode);
    return replyJson({ language: "vi", theme: "light", accent: "petrol", text_size: "normal", speed_unit: "MB/s", mode, columns: [], toolbar: [], sound: false, ask_before_adding: true, notify_when_done: true, ask_before_removing: true });
  }
  if (path === "/api/v1/operations") {
    return failOperation ? replyProblem(422, "setting.invalid") : replyJson({ id: "op_1", state: "done", total: 0, results: [], undo_until: null }, 202);
  }
  return replyProblem(404, "test.404");
}

beforeEach(() => {
  seen = [];
  running = 0;
  mode = "simple";
  failOperation = false;
  setListSelection(undefined);
  store.setConnection("open");
  vi.stubGlobal("matchMedia", () => ({ matches: false, media: "", addEventListener: () => undefined, removeEventListener: () => undefined, dispatchEvent: () => false }));
  vi.stubGlobal("fetch", async (request: Request) => {
    const url = new URL(request.url);
    const text = await request.text();
    const body = text === "" ? undefined : (JSON.parse(text) as Record<string, unknown>);
    seen.push({ method: request.method, path: url.pathname, query: url.search, body });
    return reply(url.pathname, request.method, url.searchParams, body);
  });
});

afterEach(() => {
  cleanup();
  setListSelection(undefined);
  vi.unstubAllGlobals();
  stubRequest();
});

const here = { path: "/downloads", element: <p>list</p> };
const many = { path: "/downloads/add/many", element: <p>many</p> };

function open(address = "/downloads/palette", entries = [address]) {
  const router = createMemoryRouter([...views.filter((view) => view.path !== "/downloads"), here, many], { initialEntries: entries, initialIndex: entries.length - 1 });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const input = () => screen.getByRole("searchbox", { name: "Tìm file, lệnh hoặc trang" });
const titles = () => screen.getAllByRole("button").filter((b) => b.classList.contains("palette-row")).map((b) => b.querySelector(".palette-title")?.textContent);

test("AC1 an empty query shows three commands then the newest files, 8 rows, with a kind or a site under each", async () => {
  open();
  await screen.findByText("ubuntu-24.04.3-desktop-amd64.iso");
  expect(input()).toHaveFocus();
  expect(titles()).toEqual(["Thêm link", "Thêm hàng loạt", "Đổi cách hiển thị", ...FILES.slice(0, 5).map(([name]) => name)]);
  expect(screen.getAllByText("Lệnh")).toHaveLength(3);
  expect(screen.getByText("releases.ubuntu.com")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Dừng tất cả/ })).toBeNull();
  const read = seen.find((call) => call.path === "/api/v1/downloads" && call.query.includes("limit"));
  expect(new URLSearchParams(read?.query).get("limit")).toBe("8");
});

test("AC2 'cai dat' and Enter opens the settings page without a mouse", async () => {
  const user = userEvent.setup();
  const router = open();
  await user.keyboard("cai dat{Enter}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/settings"));
});

test("AC2 'blen' puts the Blender file first and Enter opens it", async () => {
  const user = userEvent.setup();
  const router = open();
  await user.keyboard("blen");
  await waitFor(() => expect(titles()[0]).toBe("Big Buck Bunny 2160p 60fps.mp4".includes("blen") ? "Big Buck Bunny 2160p 60fps.mp4" : "blender-5.0.1-windows-x64.msi"));
  expect(titles()).toEqual(["blender-5.0.1-windows-x64.msi"]);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/dl_2/overview"));
});

test("a query with no answer says so", async () => {
  const user = userEvent.setup();
  open();
  await user.keyboard("zzzz");
  expect(await screen.findByText("Không tìm thấy gì.")).toBeTruthy();
});

test("AC4 arrows and Tab reach every row, Enter runs the focused one", async () => {
  const user = userEvent.setup();
  const router = open();
  await screen.findByText("vlc-3.0.21-win64.exe");
  await user.keyboard("{ArrowDown}");
  expect(screen.getByRole("button", { name: /Thêm link/ })).toHaveFocus();
  await user.keyboard("{ArrowDown}{ArrowDown}{ArrowUp}");
  expect(screen.getByRole("button", { name: /Thêm hàng loạt/ })).toHaveFocus();
  await user.keyboard("{ArrowUp}{ArrowUp}");
  expect(input()).toHaveFocus();
  await user.tab();
  expect(screen.getByRole("button", { name: /Thêm link/ })).toHaveFocus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/add"));
});

test("the two adding commands go to their pages", async () => {
  const user = userEvent.setup();
  const router = open();
  await user.keyboard("hang loat{Enter}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/add/many"));
});

test("AC4 axe finds no fault", async () => {
  open();
  await screen.findByText("vlc-3.0.21-win64.exe");
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});

test("AC3 when the engine does not answer the message shows, commands are locked and the text stays", async () => {
  const user = userEvent.setup();
  open();
  await user.keyboard("them link");
  await screen.findByRole("button", { name: /Thêm link/ });
  store.setConnection("engine_stopped");
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByRole("button", { name: /Thêm link/ })).toBeDisabled();
  expect(input()).toHaveValue("them link");
  await user.keyboard("{Enter}");
  expect(screen.getByText("Mất kết nối")).toBeTruthy();
});

test("'pause all' is offered only while something runs, and runs one operation", async () => {
  running = 2;
  const user = userEvent.setup();
  const router = open("/downloads/palette", ["/downloads", "/downloads/palette"]);
  await user.keyboard("dung tat");
  await user.click(await screen.findByRole("button", { name: /Dừng tất cả/ }));
  await waitFor(() => expect(seen.some((call) => call.path === "/api/v1/operations")).toBe(true));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("a failed pause stays open and tells the code", async () => {
  running = 1;
  failOperation = true;
  const user = userEvent.setup();
  open();
  await user.keyboard("dung tat");
  await user.click(await screen.findByRole("button", { name: /Dừng tất cả/ }));
  expect(await screen.findByText("Không dừng được. Mã lỗi: setting.invalid")).toBeTruthy();
  expect(input()).toHaveValue("dung tat");
});

test("'change the view' switches between simple and full and closes", async () => {
  const user = userEvent.setup();
  const router = open("/downloads/palette", ["/downloads", "/downloads/palette"]);
  await user.keyboard("doi cach{Enter}");
  await waitFor(() => expect(mode).toBe("full"));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("Ctrl+K opens it from any page and Escape goes back", async () => {
  const user = userEvent.setup();
  const router = createMemoryRouter(routes, { initialEntries: ["/queues"] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  await user.keyboard("{Control>}k{/Control}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/palette"));
  await user.keyboard("{Control>}k{/Control}");
  expect(router.state.location.pathname).toBe("/downloads/palette");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/queues"));
});

test("opened by its address alone, closing goes to the list", async () => {
  const user = userEvent.setup();
  const router = open();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("AC2 given a selection in the list, when the palette Remove runs, then V28 opens with those ids", async () => {
  const user = userEvent.setup();
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 1000 });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 720 });
  const router = createMemoryRouter(routes, { initialEntries: ["/downloads"] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  await screen.findByText("ubuntu-24.04.3-desktop-amd64.iso");
  await user.click(screen.getByRole("checkbox", { name: "Chọn ubuntu-24.04.3-desktop-amd64.iso" }));
  await user.click(screen.getByRole("checkbox", { name: "Chọn Big Buck Bunny 2160p 60fps.mp4" }));
  await user.keyboard("{Control>}k{/Control}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/palette"));
  await user.keyboard("xoa{Enter}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/remove"));
  expect(router.state.location.search).toBe("?ids=dl_0,dl_1");
  expect(await screen.findByRole("dialog", { name: "Xóa 2 mục?" })).toBeTruthy();
});

test("palette Remove uses all=1 when all downloads are selected and is absent with no selection", async () => {
  const user = userEvent.setup();
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 1000 });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 720 });
  const router = createMemoryRouter(routes, { initialEntries: ["/downloads"] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  await screen.findByText("ubuntu-24.04.3-desktop-amd64.iso");
  await user.keyboard("{Control>}k{/Control}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/palette"));
  await user.keyboard("xoa");
  expect(screen.queryByRole("button", { name: /^Xóa/ })).toBeNull();
  await user.keyboard("{Escape}");
  await screen.findByText("ubuntu-24.04.3-desktop-amd64.iso");
  await user.click(screen.getByRole("checkbox", { name: "Chọn tất cả" }));
  await user.keyboard("{Control>}k{/Control}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/palette"));
  await user.keyboard("xoa{Enter}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/remove"));
  expect(router.state.location.search).toBe("?all=1&count=9");
});

test("leaving the downloads list clears the selection so palette Remove is not offered on another page", async () => {
  const user = userEvent.setup();
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 1000 });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 720 });
  const router = createMemoryRouter(routes, { initialEntries: ["/downloads"] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  await screen.findByText("ubuntu-24.04.3-desktop-amd64.iso");
  await user.click(screen.getByRole("checkbox", { name: "Chọn ubuntu-24.04.3-desktop-amd64.iso" }));
  await router.navigate("/queues");
  await user.keyboard("{Control>}k{/Control}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/palette"));
  await user.keyboard("xoa");
  expect(screen.queryByRole("button", { name: /^Xóa/ })).toBeNull();
});
