// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ACCENTS } from "../data/index.ts";
import { store } from "../data/store.ts";
import { replyJson, replyProblem, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { ColumnsPage } from "../views/downloads/ColumnPicker.tsx";
import { DownloadList } from "../views/downloads/DownloadList.tsx";

const client = vi.hoisted(() => ({ start: () => () => undefined, retry: vi.fn() }));
vi.mock("../data/events.ts", () => ({ getClient: () => client, subscribe: () => () => undefined }));
stubRequest();

type Seen = { method: string; path: string; body: unknown; ifMatch: string | null };

let seen: Seen[];
let columns: string[];
let toolbar: string[];
let rows: Row[];
let revision = 0;
let failSave: boolean;
let failPause: boolean;
let failResume: boolean;
let downloadStatus: number;
const opened = vi.fn();

function item(id = "dl_1", state = "running", name = "ubuntu.iso") {
  return {
    id, name, site: "releases.ubuntu.com", url: "https://example.com/x", kind: "program", state,
    desired_state: state === "paused" ? "paused" : "running", hold: null, failure: null, done: 3_600_000_000, size: 5_900_000_000, verified: "unchecked", page_url: null,
    added_at: "2026-03-01T00:00:00.000Z", revision,
    extras: { lane: null, proxy: null, credential: null, headers: [], checksum: null, in_order: false, browser_like: true, start_at: null, stop_queue_after: false, node: null, when_done: "nothing" },
  };
}

type Row = ReturnType<typeof item>;

function preferences() {
  return {
    language: "vi", theme: "light", accent: ACCENTS[0], text_size: "normal", speed_unit: "MB/s", mode: "simple",
    columns, toolbar, sound: false, ask_before_adding: true, notify_when_done: true, ask_before_removing: true,
  };
}

function kept<T>(value: T | undefined, fallback: T): T {
  return value === undefined ? fallback : value;
}

function preferencesAnswer(method: string, body: Record<string, unknown> | undefined): Response | undefined {
  if (method === "GET") return replyJson(preferences());
  if (method !== "PATCH") return undefined;
  if (failSave) return replyProblem(422, "setting.invalid");
  const patch = body as { columns?: string[]; toolbar?: string[] };
  columns = kept(patch.columns, columns);
  toolbar = kept(patch.toolbar, toolbar);
  return replyJson(preferences());
}

function operationAnswer(body: Record<string, unknown> | undefined): Response {
  const action = body?.action;
  if (action === "pause" && failPause) return replyProblem(422, "setting.invalid");
  if (action === "resume" && failResume) return replyProblem(422, "engine.unreachable");
  return replyJson({ id: "op_1", state: "done", total: 0, results: [], undo_until: null });
}

function readDownload(id: string): Response {
  const row = rows.find((entry) => entry.id === id);
  return row === undefined ? replyProblem(404, "download.missing") : replyJson(row);
}

function patchDownload(id: string, body: Record<string, unknown> | undefined): Response {
  if (downloadStatus === 412) return replyProblem(412, "revision.old");
  if (downloadStatus !== 200) return replyProblem(downloadStatus);
  const row = rows.find((entry) => entry.id === id) ?? item();
  const extras = kept(body?.extras as Row["extras"] | undefined, row.extras);
  const desired = kept(body?.desired_state as string | undefined, row.desired_state);
  return replyJson({ ...row, desired_state: desired, extras });
}

function downloadAnswer(id: string | undefined, method: string, body: Record<string, unknown> | undefined): Response | undefined {
  if (id === undefined) return undefined;
  if (method === "GET") return readDownload(id);
  if (method === "PATCH") return patchDownload(id, body);
  return undefined;
}

function answer(path: string, method: string, body: Record<string, unknown> | undefined): Response {
  if (path === "/api/v1/me/preferences") return kept(preferencesAnswer(method, body), replyProblem(404, "test.404"));
  if (path === "/api/v1/downloads" && method === "GET") return replyJson({ items: rows, next: null, total: rows.length });
  if (path === "/api/v1/operations" && method === "POST") return operationAnswer(body);
  const matched = path.match(/^\/api\/v1\/downloads\/([^/]+)$/);
  const id = matched === null ? undefined : matched[1];
  return kept(downloadAnswer(id, method, body), replyProblem(404, "test.404"));
}

function install(): void {
  vi.stubGlobal("fetch", async (request: Request) => {
    const url = new URL(request.url);
    const text = await request.text();
    const body = text === "" ? undefined : JSON.parse(text) as Record<string, unknown>;
    seen.push({ method: request.method, path: url.pathname, body, ifMatch: request.headers.get("If-Match") });
    return answer(url.pathname, request.method, body);
  });
}

function media(matches: boolean) {
  return { matches, media: "", addEventListener: () => undefined, removeEventListener: () => undefined, dispatchEvent: () => false };
}

beforeEach(() => {
  seen = [];
  columns = ["name", "size"];
  toolbar = ["add", "pause_all"];
  revision += 1;
  rows = [item()];
  failSave = false;
  failPause = false;
  failResume = false;
  downloadStatus = 200;
  opened.mockReset();
  store.setConnection("open");
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 1000 });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 720 });
  vi.stubGlobal("matchMedia", () => media(false));
  vi.stubGlobal("open", opened);
  install();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  stubRequest();
});

function mount(path = "/downloads") {
  const router = createMemoryRouter(
    [
      { path: "/downloads", element: <DownloadList /> },
      { path: "/downloads/columns", element: <ColumnsPage /> },
      { path: "/downloads/add", element: <p>add-page</p> },
      { path: "/downloads/remove", element: <p>remove-page</p> },
      { path: "/downloads/:id/menu", element: <p>menu-page</p> },
      { path: "/schedule", element: <p>schedule-page</p> },
    ],
    { initialEntries: [path] },
  );
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const headers = () => within(screen.getByRole("grid", { name: "Danh sách file tải" })).getAllByRole("columnheader").map((cell) => cell.textContent);
const patches = (path: string) => seen.filter((entry) => entry.method === "PATCH" && entry.path === path);

test("AC1 given columns name and size saved in browser A, browser B of the same user shows those two", async () => {
  mount();
  expect(await screen.findByRole("columnheader", { name: "Dung lượng" })).toBeTruthy();
  expect(headers()).toEqual(["", "Tên file", "Dung lượng", "Thao tác khác"]);
  const row = screen.getAllByRole("row")[1] as HTMLElement;
  expect(row).toHaveTextContent("ubuntu.iso");
  expect(row).toHaveTextContent("5,9 GB");
  expect(row).not.toHaveTextContent("releases.ubuntu.com");
  expect(screen.queryByRole("columnheader", { name: "Tiến độ" })).toBeNull();
});

test("AC2 a stored column rating that does not exist is left out and the others are shown", async () => {
  columns = ["name", "rating", "size"];
  toolbar = ["add", "bogus", "schedule"];
  mount();
  expect(await screen.findByRole("columnheader", { name: "Dung lượng" })).toBeTruthy();
  expect(headers()).toEqual(["", "Tên file", "Dung lượng", "Thao tác khác"]);
  expect(screen.queryByText("rating")).toBeNull();
  expect(screen.getByRole("button", { name: "Thêm" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Lịch" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "bogus" })).toBeNull();
});

test("the column list saves a switch and a move, and a 422 stays on the old choice", async () => {
  const user = userEvent.setup();
  mount();
  await screen.findByRole("columnheader", { name: "Dung lượng" });
  await user.click(screen.getByRole("button", { name: "Chọn cột" }));
  expect(await screen.findByRole("heading", { name: "Cột và thanh công cụ" })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Đưa xuống: Tên file" }));
  await waitFor(() => expect(patches("/api/v1/me/preferences").at(-1)?.body).toEqual({ columns: ["size", "name"] }));
  expect(headers()).toEqual(["", "Dung lượng", "Tên file", "Thao tác khác"]);
  await user.click(screen.getByRole("button", { name: "Đưa lên: Tên file" }));
  await waitFor(() => expect(patches("/api/v1/me/preferences").at(-1)?.body).toEqual({ columns: ["name", "size"] }));
  const before = patches("/api/v1/me/preferences").length;
  await user.click(screen.getByRole("button", { name: "Đưa lên: Tiến độ" }));
  expect(patches("/api/v1/me/preferences")).toHaveLength(before);
  await user.click(screen.getByRole("switch", { name: "Tiến độ" }));
  await waitFor(() => expect(columns).toEqual(["name", "progress", "size"]));
  expect(screen.getByRole("columnheader", { name: "Tiến độ" })).toBeTruthy();
  await user.click(screen.getByRole("switch", { name: "Lịch" }));
  await waitFor(() => expect(toolbar).toEqual(["add", "pause_all", "schedule"]));
  failSave = true;
  await user.click(screen.getByRole("switch", { name: "Dung lượng" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Chưa lưu được. Mã lỗi: setting.invalid");
  expect(screen.getByRole("switch", { name: "Dung lượng" })).toBeChecked();
  await user.click(screen.getByRole("button", { name: "Đóng" }));
  expect(screen.queryByRole("heading", { name: "Cột và thanh công cụ" })).toBeNull();
});

test("toolbar buttons pause, resume, stop after this file, and open add and schedule", async () => {
  const user = userEvent.setup();
  toolbar = ["add", "pause_all", "resume_all", "stop_after", "schedule"];
  mount();
  await screen.findByRole("button", { name: "Dừng sau file này" });
  await user.click(screen.getByRole("button", { name: "Dừng tất cả" }));
  await waitFor(() => expect(seen.some((entry) => entry.path === "/api/v1/operations" && (entry.body as { action?: string }).action === "pause")).toBe(true));
  expect(screen.queryByRole("alert")).toBeNull();
  failPause = true;
  await user.click(screen.getByRole("button", { name: "Dừng tất cả" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Chưa làm được. Mã lỗi: setting.invalid");
  failPause = false;
  await user.click(screen.getByRole("button", { name: "Tải tiếp tất cả" }));
  await waitFor(() => expect(seen.some((entry) => (entry.body as { action?: string } | undefined)?.action === "resume")).toBe(true));
  failResume = true;
  await user.click(screen.getByRole("button", { name: "Tải tiếp tất cả" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Chưa làm được. Mã lỗi: engine.unreachable");
  failResume = false;
  await user.click(screen.getByRole("button", { name: "Dừng sau file này" }));
  await waitFor(() => expect(patches("/api/v1/downloads/dl_1")).toHaveLength(1));
  expect(patches("/api/v1/downloads/dl_1")[0]).toMatchObject({ ifMatch: `"${revision}"`, body: { extras: { stop_queue_after: true } } });
  downloadStatus = 412;
  await user.click(screen.getByRole("button", { name: "Dừng sau file này" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Chưa làm được. Mã lỗi: revision.old");
});

test("a failed stop and a paused list leave stop-after unable or reported", async () => {
  const user = userEvent.setup();
  toolbar = ["stop_after"];
  rows = [item("dl_1", "paused", "paused.iso")];
  mount();
  const stopped = await screen.findByRole("button", { name: "Dừng sau file này" });
  expect(stopped).toBeDisabled();
  cleanup();
  rows = [item()];
  downloadStatus = 422;
  mount();
  await user.click(await screen.findByRole("button", { name: "Dừng sau file này" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Chưa làm được. Mã lỗi: test.422");
});

test("add and schedule leave the list, and an empty toolbar draws no buttons", async () => {
  const user = userEvent.setup();
  toolbar = ["add", "schedule"];
  const router = mount();
  await user.click(await screen.findByRole("button", { name: "Thêm" }));
  expect(router.state.location.pathname).toBe("/downloads/add");
  cleanup();
  const again = mount();
  await user.click(await screen.findByRole("button", { name: "Lịch" }));
  expect(again.state.location.pathname).toBe("/schedule");
  cleanup();
  toolbar = [];
  columns = [];
  mount();
  await screen.findByRole("button", { name: "Chọn cột" });
  expect(screen.queryByRole("button", { name: "Thêm" })).toBeNull();
  expect(headers()).toEqual(["", "Tên file", "Tiến độ", "Tốc độ", "Còn lại", "Thao tác khác"]);
});

test("a lost connection disables the toolbar and the column switches", async () => {
  store.setConnection("offline");
  toolbar = ["add", "stop_after"];
  mount("/downloads/columns");
  expect(await screen.findByRole("button", { name: "Thêm" })).toBeDisabled();
  expect(screen.getByRole("switch", { name: "Tên file" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Đưa lên: Tên file" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Đưa xuống: Trang web" })).toBeDisabled();
});

test("the columns page lists every switch, and a chosen row still pauses, resumes, saves and opens its menu", async () => {
  const user = userEvent.setup();
  columns = ["name", "progress", "size", "speed", "left", "added", "site"];
  toolbar = ["add"];
  mount("/downloads/columns");
  expect(await screen.findByRole("switch", { name: "Trang web" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "Thêm" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "Lịch" })).not.toBeChecked();
  cleanup();
  rows = [item("dl_run", "running", "run.iso"), item("dl_pause", "paused", "pause.iso"), item("dl_queue", "queued", "queue.iso"), item("dl_done", "completed", "done.iso")];
  columns = ["name"];
  const router = mount();
  expect(await screen.findAllByRole("button", { name: "Tạm dừng" })).toHaveLength(2);
  expect(screen.getByRole("button", { name: "Tiếp tục" })).toBeTruthy();
  await user.click(screen.getAllByRole("button", { name: "Tạm dừng" })[0] as HTMLElement);
  await waitFor(() => expect(patches("/api/v1/downloads/dl_run")).toHaveLength(1));
  await user.click(screen.getByRole("button", { name: "Tiếp tục" }));
  await waitFor(() => expect(patches("/api/v1/downloads/dl_pause")).toHaveLength(1));
  await user.click(screen.getByRole("button", { name: "Tải về máy này" }));
  expect(opened).toHaveBeenCalledWith("/api/v1/downloads/dl_done/content", "_self");
  await user.click(screen.getAllByRole("button", { name: "Thao tác khác" })[0] as HTMLElement);
  expect(router.state.location.pathname).toBe("/downloads/dl_run/menu");
  cleanup();
  rows = [item(), item("dl_2", "paused", "second.iso")];
  columns = ["name", "size"];
  mount();
  await screen.findByRole("columnheader", { name: "Dung lượng" });
  fireEvent.click(screen.getByRole("checkbox", { name: "Chọn ubuntu.iso" }));
  expect(screen.getByRole("checkbox", { name: "Chọn ubuntu.iso" })).toBeChecked();
  expect(screen.getAllByRole("row")[1]).toHaveAttribute("aria-current", "true");
  expect(screen.getAllByRole("row")[1]).toHaveAttribute("aria-selected", "true");
  fireEvent.click(screen.getByRole("checkbox", { name: "Chọn second.iso" }), { shiftKey: true });
  expect(screen.getByRole("checkbox", { name: "Chọn second.iso" })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: "Chọn ubuntu.iso" })).toBeChecked();
  expect(screen.getAllByRole("row")[2]).toHaveAttribute("aria-current", "true");
});

test("AC1 given two selected downloads, when the toolbar Remove is clicked, then the route has ids=a,b", async () => {
  const user = userEvent.setup();
  toolbar = ["add", "remove"];
  rows = [item("a", "running", "first.iso"), item("b", "paused", "second.iso"), item("c", "paused", "third.iso")];
  const router = mount();
  const removeButton = await screen.findByRole("button", { name: "Xóa" });
  expect(removeButton).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox", { name: "Chọn first.iso" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Chọn second.iso" }));
  expect(removeButton).toBeEnabled();
  await user.click(removeButton);
  expect(router.state.location.pathname + router.state.location.search).toBe("/downloads/remove?ids=a,b");
  expect(await screen.findByText("remove-page")).toBeTruthy();
});

test("toolbar Remove uses all=1 when every download is chosen and disables when cleared", async () => {
  const user = userEvent.setup();
  toolbar = ["remove"];
  rows = [item("a", "running", "first.iso"), item("b", "paused", "second.iso")];
  const router = mount();
  const removeButton = await screen.findByRole("button", { name: "Xóa" });
  expect(removeButton).toBeDisabled();
  await user.click(screen.getByRole("checkbox", { name: "Chọn tất cả" }));
  expect(removeButton).toBeEnabled();
  await user.click(removeButton);
  expect(router.state.location.pathname + router.state.location.search).toBe("/downloads/remove?all=1&count=2");
});

test("AC3 old saved toolbar preferences without remove still apply and allow turning remove on", async () => {
  const user = userEvent.setup();
  toolbar = ["add", "pause_all"];
  mount();
  expect(await screen.findByRole("button", { name: "Thêm" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Dừng tất cả" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Xóa" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Chọn cột" }));
  const removeSwitch = await screen.findByRole("switch", { name: "Xóa" });
  expect(removeSwitch).not.toBeChecked();
  await user.click(removeSwitch);
  await waitFor(() => expect(toolbar).toEqual(["add", "pause_all", "remove"]));
});
