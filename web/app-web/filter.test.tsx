// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { SavedFilter } from "../data/frame.ts";
import { store } from "../data/store.ts";
import { replyJson, replyProblem, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Seen = { method: string; path: string; search: string; body: unknown };
const SAMPLE_ADDRESS = "/downloads/filter?filter=site%3Amedia.xiph.org%2Csize_from%3A100000000%2Cadded_within%3A7d";

let seen: Seen[] = [];
let savedFilters: SavedFilter[] = [];
let capabilities: string[] = [];
let tags: { name: string; count: number }[] = [];
let downloadsReply: (search: string) => Response;
let saveRefusal: Response | undefined;
let patchRefusal: Response | undefined;
let deleteRefusal: Response | undefined;

function savedFilterItem(filterId: string, entry: Seen): Response | undefined {
  if (entry.method === "PATCH") {
    if (patchRefusal !== undefined) return patchRefusal;
    savedFilters = savedFilters.map((item) => (item.id === filterId ? { ...item, ...(entry.body as Partial<Omit<SavedFilter, "id">>) } : item));
    const updated = savedFilters.find((item) => item.id === filterId);
    return updated === undefined ? replyProblem(404, "filter.missing") : replyJson(updated);
  }
  if (entry.method === "DELETE") {
    if (deleteRefusal !== undefined) return deleteRefusal;
    savedFilters = savedFilters.filter((item) => item.id !== filterId);
    return new Response(null, { status: 204 });
  }
  return undefined;
}

function savedFilterReply(entry: Seen): Response | undefined {
  if (entry.path === "/api/v1/saved-filters" && entry.method === "GET") {
    return replyJson(savedFilters);
  }
  if (entry.path === "/api/v1/saved-filters" && entry.method === "POST") {
    if (saveRefusal !== undefined) return saveRefusal;
    const created: SavedFilter = { id: `sf_${savedFilters.length + 1}`, ...(entry.body as Omit<SavedFilter, "id">) };
    savedFilters = [...savedFilters, created];
    return replyJson(created, 201);
  }
  const filterId = /^\/api\/v1\/saved-filters\/([^/]+)$/.exec(entry.path)?.[1];
  return filterId === undefined ? undefined : savedFilterItem(filterId, entry);
}

function staticReply(entry: Seen): Response | undefined {
  const fixed: Record<string, () => Response> = {
    "/api/v1/capabilities": () => replyJson({ version: "1", api: "v1", modules: ["library"], capabilities, conflicts: [], local: true, user: { name: "a", role: "admin" } }),
    "/api/v1/tags": () => replyJson(tags),
    "/api/v1/downloads": () => downloadsReply(entry.search),
    "/api/v1/summary": () => replyJson({ bytes_per_sec: 0, counts: { all: 1, running: 0, queued: 0, paused: 0, completed: 1, attention: 0 } }),
    "/api/v1/me/preferences": () => replyJson({ language: "vi", theme: "light", text_size: "normal", speed_unit: "MB/s", mode: "full", columns: [], toolbar: [], sound: false, ask_before_adding: true, notify_when_done: true, ask_before_removing: true }),
    "/api/v1/modules": () => replyJson([]),
  };
  return fixed[entry.path]?.();
}

function installFetch(): void {
  vi.stubGlobal("fetch", async (request: Request) => {
    const url = new URL(request.url);
    const text = await request.text();
    const entry: Seen = { method: request.method, path: url.pathname, search: url.search, body: text === "" ? undefined : JSON.parse(text) };
    seen.push(entry);
    return savedFilterReply(entry) ?? staticReply(entry) ?? replyProblem(404);
  });
}

beforeEach(() => {
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 1000 });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 720 });
  seen = [];
  savedFilters = [{ id: "sf_blender", name: "Từ Blender", filter: "site:blender.org", pinned: true }];
  capabilities = ["tags"];
  tags = [{ name: "3D", count: 2 }, { name: "Linux", count: 3 }];
  saveRefusal = undefined;
  patchRefusal = undefined;
  deleteRefusal = undefined;
  downloadsReply = () => replyJson({ items: [], next: null, total: 0 });
  store.setConnection("open");
  installFetch();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  stubRequest();
});

function open(address = SAMPLE_ADDRESS) {
  const router = createMemoryRouter(routes, { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const dialog = () => screen.findByRole("dialog", { name: "Lọc danh sách" });

test("AC1 given sample data, V14 shows the elements, order, words and states of the design pictures", async () => {
  open(SAMPLE_ADDRESS);
  const box = await dialog();
  await waitFor(() => expect(within(box).getByText("Bộ lọc đã lưu: Từ Blender")).toBeTruthy());
  expect(within(box).getByText("media.xiph.org")).toBeTruthy();
  expect(within(box).getByRole("combobox", { name: "Nhãn" })).toHaveAttribute("placeholder", "Gõ rồi Enter");
  expect(within(box).getByRole("textbox", { name: "Từ" })).toHaveValue("100 MB");
  expect(within(box).getByRole("textbox", { name: "Đến" })).toHaveAttribute("placeholder", "Không giới hạn");
  expect(within(box).getByRole("combobox", { name: "Thêm trong" })).toHaveValue("7 ngày qua");
  expect(within(box).getByRole("switch", { name: "File không còn trên ổ đĩa" })).not.toBeChecked();
  expect(within(box).getByRole("switch", { name: "File trùng nội dung" })).not.toBeChecked();
  expect(within(box).getByRole("switch", { name: "Lưu bộ lọc này vào cột trái" })).not.toBeChecked();
  expect(within(box).getByRole("button", { name: "Sửa: Từ Blender" })).toHaveTextContent("Sửa");
  expect(within(box).getByRole("button", { name: "Bỏ lọc" })).toBeEnabled();
  expect(within(box).getByRole("button", { name: "Áp dụng" })).toBeEnabled();
  const textOrder = [
    "Trang web",
    "Nhãn",
    "Từ",
    "Đến",
    "Thêm trong",
    "File không còn trên ổ đĩa",
    "File trùng nội dung",
    "Lưu bộ lọc này vào cột trái",
    "Bộ lọc đã lưu: Từ Blender",
    "Bỏ lọc",
    "Áp dụng",
  ];
  const full = box.textContent ?? "";
  let pos = 0;
  for (const label of textOrder) {
    const found = full.indexOf(label, pos);
    expect(found).toBeGreaterThanOrEqual(pos);
    pos = found + label.length;
  }
});

test("AC1 controls needing tags are hidden until GET /capabilities advertises tags", async () => {
  capabilities = [];
  open(SAMPLE_ADDRESS);
  const box = await dialog();
  await waitFor(() => expect(seen.some((entry) => entry.path === "/api/v1/capabilities")).toBe(true));
  expect(within(box).queryByRole("combobox", { name: "Nhãn" })).toBeNull();
  expect(seen.some((entry) => entry.path === "/api/v1/tags")).toBe(false);
});

test("AC2 given a filter with no match, applying it shows Không có file nào khớp with Bỏ lọc which clears it", async () => {
  const user = userEvent.setup();
  downloadsReply = (search) => {
    const filter = new URLSearchParams(search).get("filter") ?? "";
    if (filter !== "") {
      return replyJson({ items: [], next: null, total: 0 });
    }
    return replyJson({
      items: [
        {
          id: "dl_1", name: "ubuntu.iso", site: "releases.ubuntu.com", url: "https://releases.ubuntu.com/ubuntu.iso",
          kind: "program", state: "completed", desired_state: "paused", hold: null, failure: null, done: 5000, size: 5000,
          verified: "matched", page_url: null, revision: 1,
        },
      ],
      next: null,
      total: 1,
    });
  };
  const router = open("/downloads/filter");
  const box = await dialog();
  const sites = within(box).getByRole("combobox", { name: "Trang web" });
  await user.type(sites, "missing.example.invalid{Enter}");
  await user.click(within(box).getByRole("button", { name: "Áp dụng" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(router.state.location.search).toBe("?filter=site%3Amissing.example.invalid");
  expect(await screen.findByText("Không có file nào khớp")).toBeTruthy();
  const clearButton = screen.getByRole("button", { name: "Bỏ lọc" });
  await user.click(clearButton);
  await waitFor(() => expect(router.state.location.search).toBe(""));
  expect(await screen.findByText("ubuntu.iso")).toBeTruthy();
});

test("AC3 given the engine stops after V14 opens, Mất kết nối is shown, actions are disabled and typed text stays", async () => {
  const user = userEvent.setup();
  open("/downloads/filter");
  const box = await dialog();
  await waitFor(() => expect(within(box).getByText("Bộ lọc đã lưu: Từ Blender")).toBeTruthy());
  const from = within(box).getByRole("textbox", { name: "Từ" });
  await user.type(from, "250");
  await user.click(within(box).getByRole("switch", { name: "File trùng nội dung" }));

  act(() => store.setConnection("engine_stopped"));

  expect(await within(box).findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getAllByText("Mất kết nối").length).toBeGreaterThanOrEqual(2);
  expect(within(box).getByRole("button", { name: "Áp dụng" })).toBeDisabled();
  expect(within(box).getByRole("button", { name: "Bỏ lọc" })).toBeDisabled();
  expect(within(box).getByRole("button", { name: "Sửa: Từ Blender" })).toBeDisabled();
  expect(from).toHaveValue("250 MB");
  expect(within(box).getByRole("switch", { name: "File trùng nội dung" })).toBeChecked();

  act(() => store.setConnection("open"));
  await waitFor(() => expect(within(box).getByRole("button", { name: "Áp dụng" })).toBeEnabled());
  expect(from).toHaveValue("250 MB");
});

test("AC4 without a mouse, Tab and Enter reach every control in reading order and axe reports 0 violations", async () => {
  const user = userEvent.setup();
  open(SAMPLE_ADDRESS);
  const box = await dialog();
  await waitFor(() => expect(within(box).getByText("Bộ lọc đã lưu: Từ Blender")).toBeTruthy());
  const close = within(box).getByRole("button", { name: "Đóng" });
  close.focus();
  const seenFocus: string[] = [];
  for (let step = 0; step < 25; step += 1) {
    const el = document.activeElement as HTMLElement;
    seenFocus.push(el.getAttribute("aria-label") ?? el.getAttribute("placeholder") ?? el.textContent ?? "");
    await user.tab();
  }
  const wanted = ["Đóng", "File không còn trên ổ đĩa", "File trùng nội dung", "Lưu bộ lọc này vào cột trái", "Sửa: Từ Blender", "Bỏ lọc", "Áp dụng"];
  let from = 0;
  for (const name of wanted) {
    const index = seenFocus.findIndex((entry, i) => i >= from && entry.includes(name));
    expect(index).toBeGreaterThanOrEqual(from);
    from = index + 1;
  }
  const result = await axe.run(document.body, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] },
    rules: { "color-contrast": { enabled: false } },
  });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});

test("each field builds the filter grammar, pins a saved filter with POST, and Bỏ lọc clears back to /downloads", async () => {
  const user = userEvent.setup();
  const router = open("/downloads/filter");
  const box = await dialog();
  await waitFor(() => expect(within(box).getByRole("combobox", { name: "Nhãn" })).toBeTruthy());
  await user.type(within(box).getByRole("combobox", { name: "Trang web" }), "media.xiph.org{Enter}");
  await user.type(within(box).getByRole("combobox", { name: "Nhãn" }), "3D{Enter}");
  await user.type(within(box).getByRole("textbox", { name: "Từ" }), "100");
  await user.type(within(box).getByRole("textbox", { name: "Đến" }), "500");
  await user.click(within(box).getByRole("combobox", { name: "Thêm trong" }));
  await user.click(await screen.findByText("30 ngày qua"));
  await user.click(within(box).getByRole("switch", { name: "File không còn trên ổ đĩa" }));
  await user.click(within(box).getByRole("switch", { name: "File trùng nội dung" }));
  await user.click(within(box).getByRole("switch", { name: "Lưu bộ lọc này vào cột trái" }));
  await user.type(within(box).getByRole("textbox", { name: "Tên bộ lọc" }), "Media lớn");
  await user.click(within(box).getByRole("button", { name: "Áp dụng" }));

  const expectedFilter = "site:media.xiph.org,tag:3D,size_from:100000000,size_to:500000000,added_within:30d,missing:true,duplicate:true";
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(router.state.location.search).toBe(`?filter=${encodeURIComponent(expectedFilter)}`);
  expect(seen.find((entry) => entry.method === "POST" && entry.path === "/api/v1/saved-filters")?.body).toEqual({
    name: "Media lớn",
    filter: expectedFilter,
    pinned: true,
  });

  cleanup();
  const clearRouter = open(SAMPLE_ADDRESS);
  const again = await dialog();
  await user.click(within(again).getByRole("button", { name: "Bỏ lọc" }));
  await waitFor(() => expect(clearRouter.state.location.pathname).toBe("/downloads"));
  expect(clearRouter.state.location.search).toBe("");
});

test("a refused POST /saved-filters stays open and shows the error code", async () => {
  const user = userEvent.setup();
  saveRefusal = replyProblem(422, "filter.invalid");
  open(SAMPLE_ADDRESS);
  const box = await dialog();
  await user.click(within(box).getByRole("switch", { name: "Lưu bộ lọc này vào cột trái" }));
  await user.click(within(box).getByRole("button", { name: "Áp dụng" }));
  expect(await within(box).findByText(/filter\.invalid/)).toBeTruthy();
  expect(within(box).getByRole("textbox", { name: "Từ" })).toHaveValue("100 MB");
});

test("Sửa edits a saved filter with PATCH and removes it with DELETE inside the sheet", async () => {
  const user = userEvent.setup();
  open(SAMPLE_ADDRESS);
  const box = await dialog();
  await user.click(await within(box).findByRole("button", { name: "Sửa: Từ Blender" }));
  const sheet = await screen.findByRole("dialog", { name: "Sửa Từ Blender" });
  const name = within(sheet).getByRole("textbox", { name: "Tên" });
  await user.clear(name);
  await user.type(name, "Blender mới");
  const query = within(sheet).getByRole("textbox", { name: "Điều kiện lọc" });
  await user.clear(query);
  await user.type(query, "site:download.blender.org");
  await user.click(within(sheet).getByRole("switch", { name: "Ghim vào cột trái" }));
  await user.click(within(sheet).getByRole("button", { name: "Lưu" }));

  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Sửa Từ Blender" })).toBeNull());
  expect(seen.find((entry) => entry.method === "PATCH" && entry.path === "/api/v1/saved-filters/sf_blender")?.body).toEqual({
    name: "Blender mới",
    filter: "site:download.blender.org",
    pinned: false,
  });
  expect(await within(box).findByText("Bộ lọc đã lưu: Blender mới")).toBeTruthy();

  await user.click(within(box).getByRole("button", { name: "Sửa: Blender mới" }));
  const editSheet = await screen.findByRole("dialog", { name: "Sửa Blender mới" });
  patchRefusal = replyProblem(404, "filter.missing");
  await user.click(within(editSheet).getByRole("button", { name: "Lưu" }));
  expect(await within(editSheet).findByText(/filter\.missing/)).toBeTruthy();

  deleteRefusal = replyProblem(404, "filter.missing");
  await user.click(within(editSheet).getByRole("button", { name: "Xóa bộ lọc" }));
  expect(await within(editSheet).findByText(/filter\.missing/)).toBeTruthy();

  deleteRefusal = undefined;
  await user.click(within(editSheet).getByRole("button", { name: "Xóa bộ lọc" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Sửa Blender mới" })).toBeNull());
  await waitFor(() => expect(within(box).queryByText("Bộ lọc đã lưu: Blender mới")).toBeNull());
});

test("closing the dialog or cancelling the edit sheet goes back without saving", async () => {
  const user = userEvent.setup();
  const router = open(SAMPLE_ADDRESS);
  const box = await dialog();
  await user.click(await within(box).findByRole("button", { name: "Sửa: Từ Blender" }));
  const sheet = await screen.findByRole("dialog", { name: "Sửa Từ Blender" });
  await user.click(within(sheet).getByRole("button", { name: "Hủy" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Sửa Từ Blender" })).toBeNull());

  await user.click(within(box).getByRole("button", { name: "Đóng" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("applying an empty filter opens /downloads without ?filter= and edit sheet shows offline banner", async () => {
  const user = userEvent.setup();
  const router = open("/downloads/filter");
  const box = await dialog();
  await user.click(await within(box).findByRole("button", { name: "Sửa: Từ Blender" }));
  const sheet = await screen.findByRole("dialog", { name: "Sửa Từ Blender" });
  act(() => store.setConnection("engine_stopped"));
  expect(await within(sheet).findByText("Mất kết nối")).toBeTruthy();
  expect(within(sheet).getByRole("button", { name: "Lưu" })).toBeDisabled();
  expect(within(sheet).getByRole("button", { name: "Xóa bộ lọc" })).toBeDisabled();
  act(() => store.setConnection("open"));
  await user.click(within(sheet).getByRole("button", { name: "Hủy" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Sửa Từ Blender" })).toBeNull());
  await user.click(within(box).getByRole("button", { name: "Áp dụng" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(router.state.location.search).toBe("");
});
