// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { MantineProvider } from "@mantine/core";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { store } from "../data/store.ts";
import { replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import type { Resolution } from "../data/resolutions.ts";
import { PickFiles } from "../views/add/PickFiles.tsx";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

const views = routes.flatMap((route) => route.children ?? [route]);
vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

const PAGE = "https://download.blender.org/release/";

const ITEMS = [
  ["blender-5.0.1-windows-x64.msi", 378_000_000, { fits: true }],
  ["blender-5.0.1-windows-x64.zip", 412_000_000, {}],
  ["blender-5.0.1-macos-arm64.dmg", 331_000_000, {}],
  ["blender-5.0.1-linux-x64.tar.xz", 365_000_000, {}],
  ["blender-5.0.1.sha256", 1_000, { checksum: true }],
] as const;

function resolution(overrides: Partial<Resolution> = {}): Resolution {
  return {
    id: "res_1",
    state: "done",
    title: "download.blender.org",
    page_url: PAGE,
    items: ITEMS.map(([name, size, extra]) => ({
      name,
      link: `https://download.blender.org/release/${name}`,
      size,
      kind: "file",
      version: null,
      platform: null,
      fits: "fits" in extra ? extra.fits : false,
      checksum: "checksum" in extra ? extra.checksum : false,
      height: null,
      codec: null,
      language: null,
      fps: null,
      seconds: null,
      author: null,
      audio: [],
      subtitles: [],
      index: null,
      reason: null,
      released_at: null,
      prerelease: false,
      memory_bytes: null,
    })),
    failure: null,
    ...overrides,
  };
}

let engine: ReturnType<typeof startEngine>;

beforeEach(() => {
  engine = startEngine();
  engine.resolutions.set("res_1", resolution());
  engine.lists.roots = [{ id: "root_1", path: "/downloads", writable: true, default: true }];
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  store.setConnection("open");
  vi.unstubAllGlobals();
});

const ADDRESS = "/downloads/add/files?id=res_1";
const LIST = { path: "/downloads", element: <p>list</p> };

function open(address = ADDRESS) {
  const router = createMemoryRouter([LIST, ...views], { initialEntries: [address] });
  render(<Providers><RouterProvider router={router} /></Providers>);
  return router;
}

function openEnglish(address = ADDRESS) {
  const router = createMemoryRouter([
    LIST,
    { path: "/downloads/add/files", element: <LanguageProvider language="en"><PickFiles /></LanguageProvider> },
  ], { initialEntries: [address] });
  render(<MantineProvider><RouterProvider router={router} /></MantineProvider>);
  return router;
}

async function ready() {
  const router = open();
  await screen.findByRole("group", { name: "File tìm được" });
  return router;
}

test("AC1 the dialog shows the design sample and starts with only the fit and checksum chosen", async () => {
  const user = userEvent.setup();
  await ready();
  expect(screen.getByRole("dialog", { name: "Chọn file cần tải" })).toBeTruthy();
  expect(screen.getByText("Tìm thấy 5 file trên download.blender.org")).toBeTruthy();
  expect(screen.getByRole("textbox", { name: "Lọc theo tên" })).toBeTruthy();
  expect(screen.getByRole("combobox", { name: "Loại" })).toBeTruthy();
  expect(screen.getByRole("checkbox", { name: "blender-5.0.1-windows-x64.msi" })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: "blender-5.0.1.sha256" })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: "blender-5.0.1-windows-x64.zip" })).not.toBeChecked();
  expect(screen.getByText("Hợp máy này")).toBeTruthy();
  await user.click(screen.getByRole("checkbox", { name: "blender-5.0.1-windows-x64.zip" }));
  expect(screen.getByRole("checkbox", { name: "blender-5.0.1-windows-x64.zip" })).toBeChecked();
});

test("AC2 *.zip shows and selects only the matching item, then sends one add link", async () => {
  const user = userEvent.setup();
  const router = await ready();
  const search = screen.getByRole("textbox", { name: "Lọc theo tên" });
  await user.type(search, "*.zip");
  expect(screen.getByRole("checkbox", { name: "blender-5.0.1-windows-x64.zip" })).toBeChecked();
  expect(screen.queryByRole("checkbox", { name: "blender-5.0.1-windows-x64.msi" })).toBeNull();
  expect(screen.getByRole("button", { name: "Tải file đã chọn" })).toBeEnabled();
  await user.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.operations).toEqual([{
    action: "add",
    links: [{
      url: "https://download.blender.org/release/blender-5.0.1-windows-x64.zip",
      resolution: "res_1",
      page_url: PAGE,
      target: { root: "root_1", folder: "", name: "blender-5.0.1-windows-x64.zip" },
    }],
  }]);
});

test("AC3 a lost engine disables the controls and keeps the typed filter", async () => {
  const user = userEvent.setup();
  await ready();
  const search = screen.getByRole("textbox", { name: "Lọc theo tên" });
  await user.type(search, "*.zip");
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(search).toHaveValue("*.zip");
  expect(search).toBeDisabled();
  expect(screen.getByRole("combobox", { name: "Loại" })).toBeDisabled();
  expect(screen.getByRole("checkbox", { name: "blender-5.0.1-windows-x64.zip" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Quét lại, cuộn hết trang" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Tải file đã chọn" })).toBeDisabled();
});

test("the close control returns to the downloads list", async () => {
  const user = userEvent.setup();
  const router = await ready();
  await user.click(screen.getByRole("button", { name: "Đóng" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("AC4 controls follow keyboard order and the dialog has no WCAG 2.2 AA faults", async () => {
  const user = userEvent.setup();
  await ready();
  const order = [
    screen.getByRole("button", { name: "Đóng" }),
    screen.getByRole("textbox", { name: "Lọc theo tên" }),
    screen.getByRole("combobox", { name: "Loại" }),
    screen.getByRole("checkbox", { name: "Chọn tất cả" }),
    screen.getByRole("region", { name: "File tìm được" }),
    screen.getByRole("checkbox", { name: "blender-5.0.1-windows-x64.msi" }),
    screen.getByRole("checkbox", { name: "blender-5.0.1-windows-x64.zip" }),
    screen.getByRole("checkbox", { name: "blender-5.0.1-macos-arm64.dmg" }),
    screen.getByRole("checkbox", { name: "blender-5.0.1-linux-x64.tar.xz" }),
    screen.getByRole("checkbox", { name: "blender-5.0.1.sha256" }),
    screen.getByRole("button", { name: "Quét lại, cuộn hết trang" }),
    screen.getByRole("button", { name: "Tải file đã chọn" }),
  ];
  expect(order[0]).toHaveFocus();
  for (const control of order.slice(1)) {
    await user.tab();
    expect(control).toHaveFocus();
  }
  const result = await axe.run(document.body, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] } });
  expect(result.violations).toEqual([]);
});

test("the rescan button announces the selected resolution to an extension listener", async () => {
  const user = userEvent.setup();
  await ready();
  let details: unknown;
  const listen = (event: Event) => { details = (event as CustomEvent).detail; };
  globalThis.addEventListener("xdownloader:resolution-rescan", listen);
  await user.click(screen.getByRole("button", { name: "Quét lại, cuộn hết trang" }));
  expect(details).toEqual({ resolutionId: "res_1", pageUrl: PAGE });
  globalThis.removeEventListener("xdownloader:resolution-rescan", listen);
});

test("the rescan button asks the extension through the page channel with the page link", async () => {
  const user = userEvent.setup();
  await ready();
  const post = vi.spyOn(window, "postMessage");
  await user.click(screen.getByRole("button", { name: "Quét lại, cuộn hết trang" }));
  expect(post).toHaveBeenCalledWith({ channel: "xdownloader-page", type: "rescan-resolution", pageUrl: PAGE }, window.location.origin);
  post.mockRestore();
});

test("a resolution without a page announces the rescan with no page link and asks nobody", async () => {
  const user = userEvent.setup();
  engine.resolutions.set("res_1", resolution({ page_url: null }));
  await ready();
  const post = vi.spyOn(window, "postMessage");
  let details: unknown;
  const listen = (event: Event) => { details = (event as CustomEvent).detail; };
  globalThis.addEventListener("xdownloader:resolution-rescan", listen);
  await user.click(screen.getByRole("button", { name: "Quét lại, cuộn hết trang" }));
  expect(details).toEqual({ resolutionId: "res_1", pageUrl: null });
  expect(post).not.toHaveBeenCalled();
  globalThis.removeEventListener("xdownloader:resolution-rescan", listen);
  post.mockRestore();
});

test("loading keeps an in flight resolution request visible until it answers", async () => {
  let finish: (response: Response) => void = () => undefined;
  const engineFetch = globalThis.fetch;
  vi.stubGlobal("fetch", (request: Request) => {
    if (new URL(request.url).pathname === "/api/v1/resolutions/res_1") {
      return new Promise<Response>((resolve) => { finish = resolve; });
    }
    return engineFetch(request);
  });
  open();
  expect(screen.getByText("Đang tải danh sách file…")).toBeTruthy();
  await act(async () => {
    finish(new Response(JSON.stringify(resolution()), { headers: { "content-type": "application/json" } }));
  });
  expect(await screen.findByRole("group", { name: "File tìm được" })).toBeTruthy();
});

test("a missing resolution shows its API problem in the disabled dialog", async () => {
  open("/downloads/add/files?id=missing");
  expect(await screen.findByText("test.404")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải file đã chọn" })).toBeDisabled();
});

test("an absent resolution id reports the missing id and an offline pending dialog shows connection loss", async () => {
  open("/downloads/add/files");
  expect(await screen.findByText("resolution.missing")).toBeTruthy();
  cleanup();
  store.setConnection("engine_stopped");
  open("/downloads/add/files?id=missing");
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải file đã chọn" })).toBeDisabled();
});

test("running and failed resolutions show status without an actionable picker", async () => {
  engine.resolutions.set("res_1", resolution({ state: "running" }));
  open();
  expect(await screen.findByText("Đang quét trang…")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải file đã chọn" })).toBeDisabled();
  cleanup();
  engine.resolutions.set("res_1", resolution({ state: "failed", failure: null }));
  open();
  expect(await screen.findByText("resolution.failed")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải file đã chọn" })).toBeDisabled();
  cleanup();
  engine.resolutions.set("res_1", resolution({ state: "failed", failure: { code: "resolution.rejected", values: {} } }));
  open();
  expect(await screen.findByText("resolution.rejected")).toBeTruthy();
});

test("a finished resolution with no files has an empty state and a disabled add action", async () => {
  engine.resolutions.set("res_1", resolution({ items: [] }));
  open();
  expect(await screen.findByText("Không tìm thấy file nào")).toBeTruthy();
  expect(screen.getByText("Tìm thấy 0 file trên download.blender.org")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải file đã chọn" })).toBeDisabled();
});

test("an add problem stays on the picker and names the error", async () => {
  const user = userEvent.setup();
  engine.operating(() => replyProblem(422, "operation.invalid"));
  await ready();
  await user.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  expect(await screen.findByText("Không thêm được file. Mã lỗi: operation.invalid")).toBeTruthy();
  expect(screen.getByRole("dialog", { name: "Chọn file cần tải" })).toBeTruthy();
});

test("without a writable root the selected link is added without a target", async () => {
  const user = userEvent.setup();
  engine.lists.roots = [];
  const router = await ready();
  await user.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.operations).toEqual([{ action: "add", links: [
    { url: "https://download.blender.org/release/blender-5.0.1-windows-x64.msi", resolution: "res_1", page_url: PAGE },
    { url: "https://download.blender.org/release/blender-5.0.1.sha256", resolution: "res_1", page_url: PAGE },
  ] }]);
});

test("a resolution without a page sends its links without page_url", async () => {
  const user = userEvent.setup();
  engine.resolutions.set("res_1", resolution({ page_url: null }));
  const router = await ready();
  await user.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.operations[0]?.links).toEqual([
    { url: "https://download.blender.org/release/blender-5.0.1-windows-x64.msi", resolution: "res_1", target: { root: "root_1", folder: "", name: "blender-5.0.1-windows-x64.msi" } },
    { url: "https://download.blender.org/release/blender-5.0.1.sha256", resolution: "res_1", target: { root: "root_1", folder: "", name: "blender-5.0.1.sha256" } },
  ]);
});

test("English names and file sizes handle null, decimal, large, and byte values", async () => {
  const sample = resolution({
    title: null,
    items: [
      { ...resolution().items[0]!, name: "unknown.bin", size: null },
      { ...resolution().items[0]!, name: "small.zip", size: 1_500 },
      { ...resolution().items[0]!, name: "large.iso", size: 2_500_000_000 },
      { ...resolution().items[0]!, name: "ten-mb.iso", size: 10_000_000 },
      { ...resolution().items[0]!, name: "byte.txt", size: 32 },
    ],
  });
  engine.resolutions.set("res_1", sample);
  openEnglish();
  expect(await screen.findByRole("group", { name: "Files found" })).toBeTruthy();
  expect(screen.getByRole("dialog", { name: "Choose files to download" })).toBeTruthy();
  expect(screen.getByText("Found 5 files")).toBeTruthy();
  expect(screen.getByText("Size unknown")).toBeTruthy();
  expect(screen.getByText("1.5 KB")).toBeTruthy();
  expect(screen.getByText("2.5 GB")).toBeTruthy();
  expect(screen.getByText("10 MB")).toBeTruthy();
  expect(screen.getByText("32 B")).toBeTruthy();
});

test("the type selector filters to the chosen kind and picks all matching rows", async () => {
  const user = userEvent.setup();
  const original = resolution();
  const file = original.items[0]!;
  engine.resolutions.set("res_1", resolution({ items: [
    file,
    { ...file, name: "cover.webp", kind: "image", fits: false, checksum: false },
    { ...file, name: "clip.mp4", kind: "media", fits: false, checksum: false },
    { ...file, name: "index.html", kind: "page", fits: false, checksum: false },
  ] }));
  await ready();
  await user.click(screen.getByRole("combobox", { name: "Loại" }));
  await user.click(await screen.findByText("Ảnh", { exact: true }));
  expect(screen.getByRole("checkbox", { name: "cover.webp" })).toBeChecked();
  expect(screen.queryByRole("checkbox", { name: "clip.mp4" })).toBeNull();
  expect(screen.queryByRole("checkbox", { name: "index.html" })).toBeNull();
});

test("a scan that stopped at the limit says so once (XDWL-289 AC2)", async () => {
  const router = open(`${ADDRESS}&stopped=limit`);
  await screen.findByRole("group", { name: "File tìm được" });
  expect(screen.getByText("Đã dừng ở giới hạn")).toBeTruthy();
  await waitFor(() => expect(router.state.location.search).toBe("?id=res_1"));
  expect(screen.getByText("Đã dừng ở giới hạn")).toBeTruthy();
});

test("a scan that reached the end shows no limit notice", async () => {
  await ready();
  expect(screen.queryByText("Đã dừng ở giới hạn")).toBeNull();
});

test("the limit notice is also said in English", async () => {
  openEnglish(`${ADDRESS}&stopped=limit`);
  expect(await screen.findByText("Stopped at the limit")).toBeTruthy();
});

function imageResolution(count: number): Resolution {
  const base = resolution().items[0]!;
  return resolution({
    title: "gallery.example",
    items: Array.from({ length: count }, (_, index) => ({
      ...base,
      name: `photo-${index + 1}.jpg`,
      link: `https://gallery.example/photo-${index + 1}.jpg`,
      size: 50_000 + index * 1_000,
      kind: "image" as const,
      fits: false,
      checksum: false,
    })),
  });
}

test("AC1 resolution with 20 images shows lazy-loaded same-origin previews with no-referrer", async () => {
  engine.resolutions.set("res_1", imageResolution(20));
  await ready();
  const previews = Array.from(document.querySelectorAll<HTMLImageElement>("img.pick-file-thumb"));
  expect(previews).toHaveLength(20);
  previews.forEach((img, index) => {
    expect(img.getAttribute("loading")).toBe("lazy");
    expect(img.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(img.getAttribute("alt")).toBe("");
    expect(img.getAttribute("src")).toBe(`/api/v1/resolutions/res_1/entries/${index}/preview`);
  });
  expect(screen.getByRole("checkbox", { name: "photo-1.jpg" })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: "photo-20.jpg" })).toBeChecked();
  const user = userEvent.setup();
  const selectAll = screen.getByRole("checkbox", { name: "Chọn tất cả" });
  expect(selectAll).toBeChecked();
  await user.click(selectAll);
  expect(screen.getByRole("checkbox", { name: "photo-1.jpg" })).not.toBeChecked();
  await user.click(selectAll);
  expect(screen.getByRole("checkbox", { name: "photo-1.jpg" })).toBeChecked();
});

test("filtering keeps the original entry index in preview src and hides previews for non-image rows", async () => {
  const user = userEvent.setup();
  const base = resolution().items[0]!;
  engine.resolutions.set("res_1", resolution({
    items: [
      { ...base, name: "installer.msi", kind: "file", fits: false, checksum: false },
      { ...base, name: "banner.png", link: "https://gallery.example/banner.png", kind: "image", fits: false, checksum: false },
      { ...base, name: "poster.webp", link: "https://gallery.example/poster.webp", kind: "image", fits: false, checksum: false },
    ],
  }));
  await ready();
  expect(document.querySelectorAll("img.pick-file-thumb")).toHaveLength(2);
  await user.type(screen.getByRole("textbox", { name: "Lọc theo tên" }), "poster");
  const visible = Array.from(document.querySelectorAll<HTMLImageElement>("img.pick-file-thumb"));
  expect(visible).toHaveLength(1);
  expect(visible[0]?.getAttribute("src")).toBe("/api/v1/resolutions/res_1/entries/2/preview");
});

test("AC2 broken image preview falls back to a plain icon and the row still works", async () => {
  const user = userEvent.setup();
  engine.resolutions.set("res_1", imageResolution(2));
  const router = await ready();
  const previews = Array.from(document.querySelectorAll<HTMLImageElement>("img.pick-file-thumb"));
  expect(previews).toHaveLength(2);

  fireEvent.error(previews[0]!);
  expect(document.querySelectorAll("img.pick-file-thumb")).toHaveLength(1);
  const fallbacks = document.querySelectorAll('[data-preview-fallback="true"]');
  expect(fallbacks).toHaveLength(1);
  expect(fallbacks[0]?.getAttribute("aria-hidden")).toBe("true");

  const firstRow = screen.getByRole("checkbox", { name: "photo-1.jpg" });
  expect(firstRow).toBeChecked();
  await user.click(firstRow);
  expect(firstRow).not.toBeChecked();
  await user.click(firstRow);
  expect(firstRow).toBeChecked();

  const secondRow = screen.getByRole("checkbox", { name: "photo-2.jpg" });
  await user.click(secondRow);
  expect(secondRow).not.toBeChecked();

  const a11y = await axe.run(document.body, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] } });
  expect(a11y.violations).toEqual([]);

  await user.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.operations).toEqual([{
    action: "add",
    links: [{
      url: "https://gallery.example/photo-1.jpg",
      resolution: "res_1",
      page_url: PAGE,
      target: { root: "root_1", folder: "", name: "photo-1.jpg" },
    }],
  }]);
});

test("filtering after a broken preview keeps the surviving image preview intact and re-selects visible rows", async () => {
  const user = userEvent.setup();
  engine.resolutions.set("res_1", imageResolution(2));
  await ready();
  const previews = Array.from(document.querySelectorAll<HTMLImageElement>("img.pick-file-thumb"));
  expect(previews).toHaveLength(2);

  fireEvent.error(previews[0]!);
  expect(document.querySelectorAll('[data-preview-fallback="true"]')).toHaveLength(1);

  const search = screen.getByRole("textbox", { name: "Lọc theo tên" });
  await user.type(search, "photo-2");
  expect(document.querySelectorAll('[data-preview-fallback="true"]')).toHaveLength(0);
  const remaining = Array.from(document.querySelectorAll<HTMLImageElement>("img.pick-file-thumb"));
  expect(remaining).toHaveLength(1);
  expect(remaining[0]?.getAttribute("src")).toBe("/api/v1/resolutions/res_1/entries/1/preview");

  const secondRow = screen.getByRole("checkbox", { name: "photo-2.jpg" });
  await user.click(secondRow);
  expect(secondRow).not.toBeChecked();

  await user.type(search, ".jpg");
  expect(screen.getByRole("checkbox", { name: "photo-2.jpg" })).toBeChecked();
  expect(screen.getByText("1 / 1")).toBeInTheDocument();
});
