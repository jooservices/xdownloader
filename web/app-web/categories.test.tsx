// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Category, Root } from "../data/index.ts";
import { forgetSettings } from "../data/engine-settings.ts";
import { store } from "../data/store.ts";
import { sampleResponse } from "./sample-data.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({
  getClient: () => ({ start: () => () => undefined, retry: () => undefined }),
  subscribe: () => () => undefined,
}));

type LoggedRequest = { method: string; path: string; headers: Headers };
type FetchOverride = (request: Request) => Response | undefined | Promise<Response | undefined>;
let requests: LoggedRequest[];
let overrideFetch: FetchOverride | undefined;

function mockFetch(override?: FetchOverride): void { overrideFetch = override; }

function jsonResponse(value: unknown): Response {
  return new Response(JSON.stringify(value), { headers: { "content-type": "application/json" } });
}

function category(overrides: Partial<Category> = {}): Category {
  return {
    id: "cat_test",
    name: "Test",
    extensions: ["mkv"],
    sites: [],
    root: "root-sample",
    pattern: "Video",
    position: 0,
    ...overrides,
  };
}

const root = (id: string, path: string): Root => ({
  id, path, free_bytes: 100, total_bytes: 200, writable: true, default: false,
});

beforeEach(() => {
  requests = [];
  overrideFetch = undefined;
  forgetSettings();
  store.setConnection("open");
  mockFetch();
  vi.stubGlobal("fetch", async (request: Request) => {
    requests.push({ method: request.method, path: new URL(request.url).pathname, headers: request.headers });
    return await overrideFetch?.(request) ?? sampleResponse(request);
  });
});

afterEach(() => {
  cleanup();
  store.setConnection("open");
  vi.unstubAllGlobals();
});

function open(): void {
  const router = createMemoryRouter(routes, { initialEntries: ["/categories"] });
  render(<Providers><RouterProvider router={router} /></Providers>);
}

test("AC1 categories use the design order, words, sample tags, and retention setting", async () => {
  open();
  await waitFor(() => expect(screen.getByRole("heading", { level: 1, name: "Phân loại" })).toBeTruthy());
  expect(screen.getAllByRole("row").map((row) => row.textContent)).toEqual([
    "LoạiNhận theo đuôi file hoặc trang webLưu vàoThao tác",
    "Videomp4, mkv, webm/volume1/Tai ve/VideoSửa",
    "Nhạcmp3, flac, m4a/volume1/NhacSửa",
    "Phần mềmexe, msi, dmg, iso/volume1/Tai ve/Phan memSửa",
    "Bài giảnglms.hust.edu.vn/volume1/HocSửa",
  ]);
  expect(screen.getByRole("heading", { level: 2, name: "Thư mục theo mẫu" })).toBeTruthy();
  expect(screen.getByRole("heading", { level: 2, name: "Nhãn" })).toBeTruthy();
  const retention = screen.getByRole("textbox", { name: "Tự bỏ mục đã xong khỏi danh sách sau" });
  expect(retention).toHaveValue("30 ngày");
  fireEvent.blur(retention);
  expect(screen.getByRole("button", { name: "Xóa nhãn Linux" })).toBeTruthy();
});

test("AC2 the pattern preview updates as it is typed without another engine request", async () => {
  open();
  const pattern = await screen.findByRole("textbox", { name: "Mẫu: Video" });
  const count = requests.length;
  fireEvent.change(pattern, { target: { value: "{loại}/{năm}-{tháng}" } });
  expect(screen.getByText("/volume1/Tai ve/Video/2026-12/Tears of Steel 1080p.mkv")).toBeTruthy();
  fireEvent.blur(pattern);
  expect(requests).toHaveLength(count);
});

test("AC3 typed pattern survives an offline engine and actions become unavailable", async () => {
  open();
  const pattern = await screen.findByRole("textbox", { name: "Mẫu: Video" });
  const tag = screen.getByRole("button", { name: "Xóa nhãn Linux" });
  const retention = screen.getByRole("textbox", { name: "Tự bỏ mục đã xong khỏi danh sách sau" });
  await waitFor(() => expect(retention).not.toBeDisabled());
  fireEvent.change(pattern, { target: { value: "Video/{năm}" } });
  fireEvent.change(retention, { target: { value: "31" } });
  act(() => store.setConnection("engine_stopped"));
  fireEvent.blur(pattern);
  fireEvent.blur(retention);
  expect(screen.getByText("Mất kết nối tới máy đang tải")).toBeTruthy();
  expect(pattern).toHaveValue("Video/{năm}");
  expect(retention).toHaveValue("31 ngày");
  expect(tag).toBeDisabled();
  expect(screen.queryByRole("button", { name: "Thêm loại" })).toBeNull();
});

test("an open editor becomes read-only when the engine disconnects", async () => {
  const user = userEvent.setup();
  open();
  await user.click(await screen.findByRole("button", { name: "Sửa: Video" }));
  act(() => store.setConnection("engine_stopped"));
  expect(screen.getByRole("textbox", { name: "Tên loại" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Lưu" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Xóa loại" })).toBeDisabled();
});

test("AC4 Tab and Enter can open the category form", async () => {
  const user = userEvent.setup();
  open();
  await screen.findByRole("button", { name: "Thêm loại" });
  const add = screen.getByRole("button", { name: "Thêm loại" });
  add.focus();
  await user.tab({ shift: true });
  await user.tab();
  expect(add).toHaveFocus();
  await user.keyboard("{Enter}");
  expect(await screen.findByRole("dialog", { name: "Thêm loại" })).toBeTruthy();
  expect(screen.getByRole("textbox", { name: "Tên loại" })).toHaveFocus();
});

test("AC4 axe reports nothing on the loaded view, category dialog, and offline state", async () => {
  const user = userEvent.setup();
  open();
  await screen.findByRole("heading", { level: 1, name: "Phân loại" });
  await screen.findByRole("row", { name: /Video/ });
  const audit = async () => {
    const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
    expect(result.violations.map((violation) => violation.id)).toEqual([]);
  };
  await audit();
  await user.click(screen.getByRole("button", { name: "Sửa: Video" }));
  await screen.findByRole("dialog", { name: "Sửa loại" });
  await audit();
  act(() => store.setConnection("engine_stopped"));
  await screen.findByText("Mất kết nối tới máy đang tải");
  await audit();
});

test("empty categories and tags have clear empty states", async () => {
  mockFetch((request) => new URL(request.url).pathname === "/api/v1/categories" || new URL(request.url).pathname === "/api/v1/tags" ? jsonResponse([]) : undefined);
  open();
  expect(await screen.findByText("Chưa có loại nào")).toBeTruthy();
  expect(screen.getByText("Thêm một loại để xem thư mục mẫu.")).toBeTruthy();
  expect(screen.getByText("Chưa có nhãn.")).toBeTruthy();
});

test("a failed category read is announced", async () => {
  mockFetch((request) => new URL(request.url).pathname === "/api/v1/categories" ? Promise.reject(new Error("offline")) : undefined);
  open();
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByText("Không đọc được danh sách. Mã lỗi: engine.unreachable")).toBeTruthy();
});

test("a failed tag read is announced inside the tag panel", async () => {
  mockFetch((request) => new URL(request.url).pathname === "/api/v1/tags" ? Promise.reject(new Error("offline")) : undefined);
  open();
  await screen.findByRole("heading", { level: 2, name: "Nhãn" });
  expect(screen.getByText("Không đọc được danh sách. Mã lỗi: engine.unreachable")).toBeTruthy();
});

test("an unfinished category response keeps the loading placeholders visible", async () => {
  mockFetch((request) => new URL(request.url).pathname === "/api/v1/categories" ? new Promise<Response>(() => undefined) : undefined);
  open();
  expect(await screen.findByRole("status", { name: "Đang đọc danh sách" })).toBeTruthy();
});

test("an unfinished tag response keeps its loading placeholder visible", async () => {
  mockFetch((request) => new URL(request.url).pathname === "/api/v1/tags" ? new Promise<Response>(() => undefined) : undefined);
  open();
  await screen.findByRole("heading", { level: 2, name: "Nhãn" });
  expect(screen.getByRole("status", { name: "Đang đọc danh sách" })).toBeTruthy();
});

test("saved folders handle empty, missing, and Windows roots plus invalid patterns", async () => {
  const categories = [
    category({ id: "empty", name: "Trống", extensions: [], pattern: "" }),
    category({ id: "missing", name: "Thiếu", root: "unknown-root", pattern: "{bad}" }),
    category({ id: "windows", name: "Windows", root: "root-windows", pattern: "Video/{năm}" }),
    category({ id: "absolute", name: "Gốc", root: "root-absolute", pattern: "Video" }),
  ];
  const roots = [root("root-sample", "/downloads"), root("root-windows", "C:\\Downloads"), root("root-absolute", "/")];
  mockFetch((request) => {
    const path = new URL(request.url).pathname;
    if (path === "/api/v1/categories") return jsonResponse(categories);
    if (path === "/api/v1/storage/roots") return jsonResponse(roots);
    return undefined;
  });
  open();
  expect(await screen.findByRole("textbox", { name: "Mẫu: Trống" })).toBeTruthy();
  expect(screen.getByText("/downloads/Tears of Steel 1080p.mkv")).toBeTruthy();
  expect(screen.getByText("unknown-root")).toBeTruthy();
  expect(screen.getByText("C:\\Downloads\\Video")).toBeTruthy();
  expect(screen.getByText("/Video")).toBeTruthy();
  expect(screen.getByText("Mọi file và trang web")).toBeTruthy();
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Sửa: Thiếu" }));
  expect(await screen.findByRole("dialog", { name: "Sửa loại" })).toBeTruthy();
  expect(screen.getByText("Không biết từ trong mẫu: bad")).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Hủy" }));
  const pattern = screen.getByRole("textbox", { name: "Mẫu: Thiếu" });
  fireEvent.change(pattern, { target: { value: "/outside" } });
  expect(screen.getByText("Mẫu phải nằm bên trong thư mục lưu.")).toBeTruthy();
  fireEvent.change(pattern, { target: { value: "{loại}/{năm}" } });
  expect(screen.getByText("unknown-root/Thiếu/2026/Tears of Steel 1080p.mkv")).toBeTruthy();
});

test("a category cannot be saved until it has a name and a save root", async () => {
  mockFetch((request) => new URL(request.url).pathname === "/api/v1/storage/roots" ? jsonResponse([]) : undefined);
  const user = userEvent.setup();
  open();
  await user.click(await screen.findByRole("button", { name: "Thêm loại" }));
  expect(screen.getByRole("button", { name: "Lưu" })).toBeDisabled();
  expect(screen.getByRole("combobox", { name: "Thư mục lưu" })).toBeDisabled();
});

test("category forms create, report failed edits, save edits, and delete", async () => {
  let patchStatus = 500;
  let deleteStatus = 500;
  mockFetch((request) => {
    const path = new URL(request.url).pathname;
    if (request.method === "POST" && path === "/api/v1/categories") return new Response(null, { status: 201 });
    if (request.method === "PATCH" && path.startsWith("/api/v1/categories/")) return new Response(null, { status: patchStatus });
    if (request.method === "DELETE" && path.startsWith("/api/v1/categories/")) return new Response(null, { status: deleteStatus });
    return undefined;
  });
  const user = userEvent.setup();
  open();
  await user.click(await screen.findByRole("button", { name: "Thêm loại" }));
  const name = await screen.findByRole("textbox", { name: "Tên loại" });
  fireEvent.change(name, { target: { value: "Tài liệu" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Đuôi file, cách nhau bằng dấu phẩy" }), { target: { value: "pdf, docx" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Trang web, cách nhau bằng dấu phẩy" }), { target: { value: "docs.example.org" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Mẫu" }), { target: { value: "Tài liệu/{năm}" } });
  await user.click(screen.getByRole("button", { name: "Xóa thư mục lưu" }));
  expect(screen.getByRole("button", { name: "Lưu" })).toBeDisabled();
  await user.click(screen.getByRole("button", { name: "Hủy" }));
  await user.click(screen.getByRole("button", { name: "Thêm loại" }));
  fireEvent.change(await screen.findByRole("textbox", { name: "Tên loại" }), { target: { value: "Tài liệu" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Đuôi file, cách nhau bằng dấu phẩy" }), { target: { value: "pdf, docx" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Trang web, cách nhau bằng dấu phẩy" }), { target: { value: "docs.example.org" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Mẫu" }), { target: { value: "Tài liệu/{năm}" } });
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(requests.some((request) => request.method === "POST" && request.path === "/api/v1/categories")).toBe(true);

  await user.click(screen.getByRole("button", { name: "Sửa: Video" }));
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("dialog", { name: "Sửa loại" })).toBeTruthy();
  patchStatus = 204;
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  await user.click(screen.getByRole("button", { name: "Sửa: Video" }));
  await user.click(screen.getByRole("button", { name: "Xóa loại" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("dialog", { name: "Sửa loại" })).toBeTruthy();
  deleteStatus = 204;
  await user.click(screen.getByRole("button", { name: "Xóa loại" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("tag deletion reports failures and reloads tags after success", async () => {
  let status = 500;
  mockFetch((request) => request.method === "DELETE" && new URL(request.url).pathname === "/api/v1/tags/Linux" ? new Response(null, { status }) : undefined);
  const user = userEvent.setup();
  open();
  const remove = await screen.findByRole("button", { name: "Xóa nhãn Linux" });
  await user.click(remove);
  expect(await screen.findByRole("alert")).toBeTruthy();
  status = 204;
  await user.click(remove);
  await waitFor(() => expect(requests.filter((request) => request.method === "DELETE" && request.path === "/api/v1/tags/Linux")).toHaveLength(2));
});

test("pattern edits save on Enter and blur, while a second commit waits for the first", async () => {
  let release: ((response: Response) => void) | undefined;
  mockFetch((request) => request.method === "PATCH" && new URL(request.url).pathname === "/api/v1/categories/cat_video"
    ? new Promise<Response>((resolve) => { release = resolve; })
    : undefined);
  open();
  const pattern = await screen.findByRole("textbox", { name: "Mẫu: Video" });
  fireEvent.change(pattern, { target: { value: "{loại}/{năm}" } });
  fireEvent.keyDown(pattern, { key: "x" });
  fireEvent.keyDown(pattern, { key: "Enter" });
  await waitFor(() => expect(requests.filter((request) => request.method === "PATCH" && request.path === "/api/v1/categories/cat_video")).toHaveLength(1));
  fireEvent.blur(pattern);
  expect(requests.filter((request) => request.method === "PATCH" && request.path === "/api/v1/categories/cat_video")).toHaveLength(1);
  await act(async () => release?.(new Response(null, { status: 204 })));
});

test("retention uses If-Match, handles conflicts, and preserves the typed value", async () => {
  mockFetch((request) => request.method === "PATCH" && new URL(request.url).pathname === "/api/v1/modules/library/settings"
    ? new Response(JSON.stringify({ code: "settings.changed" }), { status: 412, headers: { "content-type": "application/problem+json" } })
    : undefined);
  open();
  const field = await screen.findByRole("textbox", { name: "Tự bỏ mục đã xong khỏi danh sách sau" });
  fireEvent.change(field, { target: { value: "30" } });
  fireEvent.blur(field);
  expect(requests.some((request) => request.method === "PATCH" && request.path === "/api/v1/modules/library/settings")).toBe(false);
  fireEvent.change(field, { target: { value: "31" } });
  fireEvent.blur(field);
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getAllByRole("alert").map((alert) => alert.textContent)).toContain("Cài đặt vừa được đổi ở nơi khác. Đã tải lại, hãy thử lại.");
  expect(field).toHaveValue("31 ngày");
  const patch = requests.find((request) => request.method === "PATCH" && request.path === "/api/v1/modules/library/settings");
  expect(patch?.headers.get("if-match")).toBe('"sample-1"');
});

test("retention clears its draft after a successful If-Match update", async () => {
  mockFetch((request) => request.method === "PATCH" && new URL(request.url).pathname === "/api/v1/modules/library/settings" ? new Response(null, { status: 204 }) : undefined);
  open();
  const field = await screen.findByRole("textbox", { name: "Tự bỏ mục đã xong khỏi danh sách sau" });
  fireEvent.change(field, { target: { value: "31" } });
  fireEvent.keyDown(field, { key: "x" });
  fireEvent.keyDown(field, { key: "Enter" });
  await waitFor(() => expect(requests.filter((request) => request.method === "PATCH" && request.path === "/api/v1/modules/library/settings")).toHaveLength(1));
  await waitFor(() => expect(field).toHaveValue("30 ngày"));
  expect(requests.find((request) => request.method === "PATCH")?.headers.get("if-match")).toBe('"sample-1"');
});
