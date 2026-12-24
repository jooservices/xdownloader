// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, Outlet, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { operation, replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { AddOne } from "../views/add/AddOne.tsx";
import { DownloadList } from "../views/downloads/DownloadList.tsx";

const client = vi.hoisted(() => ({ start: () => () => undefined, retry: vi.fn() }));
vi.mock("../data/events.ts", () => ({ getClient: () => client, subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;
const HEIGHT = 720;

function size(width: number, height: number): void {
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => width });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => height });
}

function narrow(on: boolean): void {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: on && query.includes("max-width"),
    media: query,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
  }));
}

let counter = 0;
function item(i: number, extra: Record<string, unknown> = {}) {
  counter += 1;
  return {
    id: `dl_${i}`, name: `file-${i}.iso`, site: "example.com", url: "https://example.com/x", kind: "program", state: "running",
    desired_state: "running", hold: null, failure: null, done: 1_000_000, size: 4_000_000, verified: "unchecked", page_url: null,
    revision: counter, ...extra,
  };
}

function page(items: unknown[], total = items.length, next: string | null = null) {
  return replyJson({ items, next, total });
}

function serve(items: Record<string, unknown>[], total = items.length) {
  items.forEach((row) => engine.downloads.set(String(row.id), row as never));
  engine.listing(() => page(items, total));
}

beforeEach(() => {
  engine = startEngine();
  size(1000, HEIGHT);
  narrow(false);
  store.setConnection("open");
  client.retry.mockClear();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  stubRequest();
});

// The list alone, as it sits in the frame; the pages it leads to are stand-ins, except the add-link dialog.
const table = [
  { path: "/downloads", element: <DownloadList /> },
  { path: "/downloads/add", element: <AddOne /> },
  { path: "/downloads/:id/:tab", element: <p>page</p> },
];

function open(address = "/downloads", mode?: "simple" | "full") {
  const routes = mode === undefined ? table : [{ element: <Outlet context={{ mode }} />, children: table }];
  const router = createMemoryRouter(routes, { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const reads = () => engine.calls.filter((c) => c.path === "/api/v1/downloads" && c.query.includes("limit")).map((c) => new URLSearchParams(c.query));
const rowsOnScreen = () => screen.getAllByRole("row").slice(1);

test("AC1 the rows show name, site, progress with its sizes, speed, time left, actions and the count", async () => {
  serve([
    item(1, { name: "ubuntu.iso", site: "releases.ubuntu.com", size: 5_900_000_000, done: 3_600_000_000 }),
    item(2, { name: "done.msi", state: "completed", verified: "matched", size: 378_000_000, done: 378_000_000 }),
  ]);
  open();
  expect(await screen.findByText("ubuntu.iso")).toBeTruthy();
  act(() => store.setProgress([{ id: "dl_1", done: 3_600_000_000, size: 5_900_000_000, bytes_per_sec: 42_500_000, left_seconds: 56 }]));
  const grid = screen.getByRole("grid", { name: "Danh sách file tải" });
  expect(within(grid).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["", "Tên file", "Tiến độ", "Tốc độ", "Còn lại", "Thao tác khác"]);
  const first = rowsOnScreen()[0] as HTMLElement;
  expect(first).toHaveTextContent("releases.ubuntu.com");
  expect(first).toHaveTextContent("61%");
  expect(first).toHaveTextContent("3,6 GB / 5,9 GB");
  expect(first).toHaveTextContent("42,5 MB/s");
  expect(first).toHaveTextContent("56 giây");
  expect(rowsOnScreen()[1]).toHaveTextContent("Đã xong, đúng nội dung · 378 MB");
  expect(screen.getByText("2 file")).toBeTruthy();
  expect(grid).toHaveAttribute("aria-rowcount", "3");
});

test("full mode adds connections, parts, lane and errors, and shows an em dash where the engine sends nothing", async () => {
  serve([item(1, { name: "ubuntu.iso" }), item(2, { state: "failed", failure: { code: "source.link_expired", values: {} } })]);
  open("/downloads", "full");
  await screen.findByText("ubuntu.iso");
  const grid = screen.getByRole("grid", { name: "Danh sách file tải" });
  expect(grid).toHaveAttribute("data-mode", "full");
  expect(within(grid).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["", "Tên file", "Tiến độ", "Tốc độ", "Còn lại", "Kết nối", "Phần", "Làn mạng", "Lỗi / thử lại", "Thao tác khác"]);
  const cells = within(rowsOnScreen()[0] as HTMLElement).getAllByRole("gridcell").map((c) => c.textContent);
  expect(cells.slice(5, 9)).toEqual(["\u2014", "\u2014", "\u2014", "\u2014"]);
  expect(rowsOnScreen()[1]).toHaveTextContent("source.link_expired");
});

test("simple mode, named by the frame, has no extra columns", async () => {
  serve([item(1)]);
  open("/downloads", "simple");
  await screen.findByText("file-1.iso");
  expect(screen.getByRole("grid", { name: "Danh sách file tải" })).toHaveAttribute("data-mode", "simple");
  expect(screen.queryByRole("columnheader", { name: "Kết nối" })).toBeNull();
});

test("the first read asks for the newest first, 100 rows", async () => {
  serve([item(1)]);
  open();
  await screen.findByText("file-1.iso");
  expect(reads()[0]?.get("sort")).toBe("-added");
  expect(reads()[0]?.get("limit")).toBe("100");
});

test("AC1 an empty engine shows the empty picture and the button opens the add-link dialog", async () => {
  serve([]);
  const router = open();
  expect(await screen.findByText("Chưa có file nào")).toBeTruthy();
  expect(screen.getByText("Dán một link vào đây, hoặc bấm tải trên trình duyệt đã cài extension.")).toBeTruthy();
  expect(screen.queryByText(/file$/)).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Thêm link" }));
  expect(router.state.location.pathname).toBe("/downloads/add");
  expect(await screen.findByRole("dialog", { name: "Thêm link" })).toBeTruthy();
});

test("AC1 while the list is read grey bars show", async () => {
  engine.listing(() => new Promise<Response>(() => undefined) as never);
  open();
  expect(await screen.findByRole("status", { name: "Đang đọc danh sách" })).toBeTruthy();
});

test("q and filter of the address are sent along; a list with no match says so", async () => {
  serve([]);
  open("/downloads?q=ubuntu&filter=state:running");
  expect(await screen.findByText("Không có file nào khớp")).toBeTruthy();
  expect(reads()[0]?.get("q")).toBe("ubuntu");
  expect(reads()[0]?.get("filter")).toBe("state:running");
  expect(screen.queryByRole("button", { name: "Thêm link" })).toBeNull();
});

test("AC4 when the engine does not answer the user sees it, and Nối lại ngay asks the feed", async () => {
  serve([item(1)]);
  open();
  await screen.findByText("file-1.iso");
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối tới máy đang tải")).toBeTruthy();
  expect(screen.queryByRole("grid")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Nối lại ngay" }));
  expect(client.retry).toHaveBeenCalledTimes(1);
  act(() => store.setConnection("open"));
  await waitFor(() => expect(reads()).toHaveLength(2));
  expect(await screen.findByText("file-1.iso")).toBeTruthy();
});

test("a list that cannot be read shows its code, and Thử lại reads it again", async () => {
  engine.listing(() => replyProblem(422, "filter.invalid"));
  open("/downloads?filter=bad");
  expect(await screen.findByText("Không đọc được danh sách. Mã lỗi: filter.invalid")).toBeTruthy();
  serve([item(1)]);
  await userEvent.click(screen.getByRole("button", { name: "Thử lại" }));
  expect(await screen.findByText("file-1.iso")).toBeTruthy();
});

test("AC2 with 10,000 rows the page holds a few rows and the scroll bar has the height of all", async () => {
  engine.listing(() => page(Array.from({ length: 100 }, (_, i) => item(i)), 10_000, "c1"));
  open();
  await screen.findByText("file-0.iso");
  expect(rowsOnScreen().length).toBeLessThanOrEqual(60);
  expect(screen.getByRole("grid")).toHaveAttribute("aria-rowcount", "10001");
  expect(screen.getByRole("rowgroup")).toHaveStyle({ height: `${10_000 * 72}px` });
  expect(screen.getByText("10000 file")).toBeTruthy();
});

test("AC3 a jump of the scroll bar to row 5000 reads with skip and draws the rows of the middle", async () => {
  engine.listing((url) => {
    const skip = Number(url.searchParams.get("skip") ?? 0);
    return page(Array.from({ length: 100 }, (_, i) => item(skip + i)), 10_000);
  });
  open();
  await screen.findByText("file-0.iso");
  const box = screen.getByLabelText("Danh sách file tải", { selector: "div[tabindex]" });
  box.scrollTop = 5000 * 72 + 38;
  fireEvent.scroll(box);
  expect(await screen.findByText("file-5000.iso")).toBeTruthy();
  expect(reads().map((q) => q.get("skip"))).toContain("4950");
  expect(rowsOnScreen().length).toBeLessThanOrEqual(60);
});

test("a row that is not read yet shows as busy until its page arrives", async () => {
  let release: (response: Response) => void = () => undefined;
  engine.listing((url) =>
    url.searchParams.has("skip") ? (new Promise<Response>((done) => void (release = done)) as never) : page(Array.from({ length: 100 }, (_, i) => item(i)), 1000),
  );
  open();
  await screen.findByText("file-0.iso");
  const box = screen.getByLabelText("Danh sách file tải", { selector: "div[tabindex]" });
  box.scrollTop = 500 * 72;
  fireEvent.scroll(box);
  expect((await screen.findAllByLabelText("Đang đọc dòng này"))[0]).toHaveAttribute("aria-busy", "true");
  release(page(Array.from({ length: 100 }, (_, i) => item(450 + i)), 1000));
  expect(await screen.findByText("file-500.iso")).toBeTruthy();
});

test("a click on a heading sorts up, then down, then back to the newest", async () => {
  serve([item(1)]);
  open();
  await screen.findByText("file-1.iso");
  const head = () => screen.getByRole("columnheader", { name: "Tên file" });
  expect(head()).toHaveAttribute("aria-sort", "none");
  const sorts = [];
  for (const expected of ["name", "-name", "-added"]) {
    await userEvent.click(within(head()).getByRole("button"));
    await waitFor(() => expect(reads().at(-1)?.get("sort")).toBe(expected));
    sorts.push(head().getAttribute("aria-sort"));
  }
  expect(sorts).toEqual(["ascending", "descending", "none"]);
  await userEvent.click(within(screen.getByRole("columnheader", { name: "Tiến độ" })).getByRole("button"));
  await waitFor(() => expect(reads().at(-1)?.get("sort")).toBe("state"));
  expect(screen.getByRole("columnheader", { name: "Tốc độ" }).querySelector("button")).toBeNull();
});

test("pause and start change desired_state of that download only", async () => {
  serve([item(1), item(2, { state: "paused", desired_state: "paused" })]);
  open();
  await screen.findByText("file-1.iso");
  await userEvent.click(screen.getByRole("button", { name: "Tạm dừng" }));
  await waitFor(() => expect(engine.patches[0]).toMatchObject({ id: "dl_1", body: { desired_state: "paused" } }));
  await userEvent.click(screen.getByRole("button", { name: "Tiếp tục" }));
  await waitFor(() => expect(engine.patches[1]).toMatchObject({ id: "dl_2", body: { desired_state: "running" } }));
});

test("a change that the engine refuses is shown with its code", async () => {
  serve([item(1)]);
  open();
  await screen.findByText("file-1.iso");
  engine.patchAnswers.push(404);
  await userEvent.click(screen.getByRole("button", { name: "Tạm dừng" }));
  expect(await screen.findByText("Chưa đổi được trạng thái")).toBeTruthy();
  expect(screen.getByRole("alert")).toHaveTextContent("Mã lỗi: test.404");
});

test("a conflict is read again by the store and is not an error", async () => {
  serve([item(1)]);
  open();
  await screen.findByText("file-1.iso");
  engine.patchAnswers.push(412);
  await userEvent.click(screen.getByRole("button", { name: "Tạm dừng" }));
  await waitFor(() => expect(engine.patches).toHaveLength(1));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("the buttons of the status: a new link and another folder open the settings, approve starts", async () => {
  serve([
    item(1, { state: "failed", failure: { code: "source.link_expired", values: {} } }),
    item(2, { state: "failed", failure: { code: "disk.full", values: { missing_bytes: "71300000000" } } }),
    item(3, { state: "held", desired_state: "paused", hold: { code: "assist.needs_consent", values: {} } }),
  ]);
  const router = open();
  await screen.findByText("Link đã hết hạn");
  await userEvent.click(screen.getByRole("button", { name: "Đổi thư mục" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/dl_2/settings"));
  await router.navigate("/downloads");
  await userEvent.click(await screen.findByRole("button", { name: "Lấy link mới" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/dl_1/settings"));
  await router.navigate("/downloads");
  await userEvent.click(await screen.findByRole("button", { name: "Đồng ý tải" }));
  await waitFor(() => expect(engine.patches[0]).toMatchObject({ id: "dl_3", body: { desired_state: "running" } }));
});

test("the dots open the page of the download and the finished one saves to this device", async () => {
  serve([item(1, { state: "completed", done: 4_000_000 })]);
  const opener = vi.fn();
  vi.stubGlobal("open", opener);
  const router = open();
  await screen.findByText("file-1.iso");
  await userEvent.click(screen.getByRole("button", { name: "Tải về máy này" }));
  expect(opener).toHaveBeenCalledWith("/api/v1/downloads/dl_1/content", "_self");
  await userEvent.click(screen.getByRole("button", { name: "Thao tác khác" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/dl_1/menu"));
});

test("boxes select one row, shift selects a range, the head box selects every loaded row", async () => {
  serve([item(1), item(2), item(3), item(4)]);
  open();
  await screen.findByText("file-1.iso");
  const box = (n: number) => screen.getByRole("checkbox", { name: `Chọn file-${n}.iso` });
  const all = screen.getByRole("checkbox", { name: "Chọn tất cả" }) as HTMLInputElement;
  fireEvent.click(box(1));
  expect(box(1)).toBeChecked();
  expect(all.indeterminate).toBe(true);
  fireEvent.click(box(1));
  expect(box(1)).not.toBeChecked();
  fireEvent.click(box(2));
  fireEvent.click(box(4), { shiftKey: true });
  expect([2, 3, 4].map((n) => (box(n) as HTMLInputElement).checked)).toEqual([true, true, true]);
  expect(box(1)).not.toBeChecked();
  fireEvent.click(box(1));
  expect(all.checked).toBe(true);
  fireEvent.click(all);
  expect([1, 2, 3, 4].map((n) => (box(n) as HTMLInputElement).checked)).toEqual([false, false, false, false]);
  fireEvent.click(all);
  expect(all.checked).toBe(true);
});

test("a shift click without an earlier click selects that one row", async () => {
  serve([item(1), item(2)]);
  open();
  await screen.findByText("file-1.iso");
  fireEvent.click(screen.getByRole("checkbox", { name: "Chọn file-2.iso" }), { shiftKey: true });
  expect(screen.getByRole("checkbox", { name: "Chọn file-2.iso" })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: "Chọn file-1.iso" })).not.toBeChecked();
});

test("on a phone the rows are 100 px high", async () => {
  narrow(true);
  serve([item(1)]);
  open();
  await screen.findByText("file-1.iso");
  expect(rowsOnScreen()[0]).toHaveStyle({ height: "100px" });
});

test("new progress changes only the row of its download", async () => {
  serve([item(1), item(2)]);
  open();
  await screen.findByText("file-1.iso");
  act(() => store.setProgress([{ id: "dl_1", done: 1_000_000, size: 4_000_000, bytes_per_sec: 1, left_seconds: 1 }]));
  const before = rowsOnScreen()[0]?.textContent;
  act(() => store.setProgress([{ id: "dl_2", done: 2_000_000, size: 4_000_000, bytes_per_sec: 1_000_000, left_seconds: 2 }]));
  expect(rowsOnScreen()[1]).toHaveTextContent("50%");
  expect(rowsOnScreen()[0]?.textContent).toBe(before);
});

test("AC5 every control can be reached with the keyboard in reading order and axe finds no fault", async () => {
  serve([item(1), item(2, { state: "failed", failure: { code: "source.link_expired", values: {} } })]);
  const user = userEvent.setup();
  open();
  await screen.findByText("file-1.iso");
  const order: string[] = [];
  for (let step = 0; step < 12; step += 1) {
    await user.tab();
    order.push(document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.textContent ?? "");
  }
  expect(order.slice(0, 7)).toEqual(["Danh sách file tải", "Chọn tất cả", "Tên file", "Tiến độ", "Chọn file-1.iso", "Tạm dừng", "Thao tác khác"]);
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false }, region: { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});

test("a download that the engine removes keeps its last read row until the list is read again", async () => {
  serve([item(1), item(2)]);
  open();
  await screen.findByText("file-1.iso");
  await act(() => store.apply({ kind: "removed", id: "dl_1" }));
  expect(screen.getByText("file-1.iso")).toBeTruthy();
});

// Select many and act by keyboard.
const five = () => serve([1, 2, 3, 4, 5].map((i) => item(i)));
const scroller = () => document.querySelector(".list-scroll") as HTMLElement;
const current = () => rowsOnScreen().filter((row) => row.getAttribute("aria-current") === "true").map((row) => row.textContent?.match(/file-\d/)?.[0]);
const chosen = () => rowsOnScreen().filter((row) => row.getAttribute("aria-selected") === "true").map((row) => row.textContent?.match(/file-\d/)?.[0]);

async function focused(address = "/downloads") {
  const router = open(address);
  await screen.findByText("file-1.iso");
  scroller().focus();
  return router;
}

test("AC1 Shift and arrows choose a range; Delete and Enter remove it and undo is offered", async () => {
  five();
  await focused();
  await userEvent.keyboard("{ArrowDown}{ArrowDown}");
  expect(current()).toEqual(["file-2"]);
  await userEvent.keyboard("{Shift>}{ArrowDown}{ArrowDown}{/Shift}");
  expect(chosen()).toEqual(["file-2", "file-3", "file-4"]);
  await userEvent.keyboard("{Delete}");
  expect(await screen.findByRole("dialog", { name: "Xóa khỏi danh sách" })).toHaveTextContent("Bạn sắp xóa 3 file");
  await userEvent.keyboard("{Enter}");
  expect(await screen.findByText("Đã xóa 3 file")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Hoàn tác" })).toBeTruthy();
  expect(engine.operations).toEqual([{ action: "remove", ids: ["dl_2", "dl_3", "dl_4"], files: "keep" }]);
  expect(chosen()).toEqual([]);
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("AC2 a row that another client removed is ignored and the others go, with no error dialog", async () => {
  five();
  const problem = { type: "x", status: 404, code: "download.missing", values: {}, request_id: "r" };
  engine.operating((body) => replyJson(operation(body, { results: [{ id: "dl_1", ok: true, problem: null }, { id: "dl_2", ok: false, problem }, { id: "dl_3", ok: true, problem: null }] }), 202));
  await focused();
  await userEvent.keyboard("{ArrowDown}{Shift>}{ArrowDown}{ArrowDown}{/Shift}{Delete}{Enter}");
  expect(await screen.findByText("Đã xóa 2 file")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("the undo button takes the operation back and goes", async () => {
  five();
  await focused();
  await userEvent.keyboard("{ArrowDown}{Delete}{Enter}");
  await userEvent.click(await screen.findByRole("button", { name: "Hoàn tác" }));
  expect(engine.reversals).toEqual(["op_1"]);
  expect(screen.queryByRole("button", { name: "Hoàn tác" })).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("an undo that the engine refuses is told with its code", async () => {
  five();
  engine.reversing(() => replyProblem(410, "operation.expired"));
  await focused();
  await userEvent.keyboard("{ArrowDown}{Delete}{Enter}");
  await userEvent.click(await screen.findByRole("button", { name: "Hoàn tác" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("operation.expired");
});

test("the offer of undo ends with the time the engine gave", async () => {
  five();
  engine.operating((body) => replyJson(operation(body, { undo_until: new Date(Date.now() + 60).toISOString() }), 202));
  await focused();
  await userEvent.keyboard("{ArrowDown}{Delete}{Enter}");
  expect(await screen.findByText("Đã xóa 1 file")).toBeTruthy();
  await waitFor(() => expect(screen.queryByText("Đã xóa 1 file")).toBeNull());
});

test("nothing to take back, nothing offered; another failure of an item is told", async () => {
  five();
  const problem = { type: "x", status: 409, code: "file.locked", values: {}, request_id: "r" };
  engine.operating((body) => replyJson(operation(body, { undo_until: null, results: [{ id: "dl_1", ok: false, problem }] }), 202));
  await focused();
  await userEvent.keyboard("{ArrowDown}{Delete}{Enter}");
  expect(await screen.findByRole("alert")).toHaveTextContent("file.locked");
  expect(screen.queryByRole("button", { name: "Hoàn tác" })).toBeNull();
});

test("an operation that is refused is told with its code and the choice stays", async () => {
  five();
  engine.operating(() => replyProblem(422, "operation.invalid"));
  await focused();
  await userEvent.keyboard("{ArrowDown}{Delete}{Enter}");
  expect(await screen.findByRole("alert")).toHaveTextContent("operation.invalid");
});

test("the dialog can be cancelled, and the files can be sent to the bin", async () => {
  five();
  await focused();
  await userEvent.keyboard("{ArrowDown}{Delete}");
  await userEvent.click(await screen.findByRole("button", { name: "Hủy" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(engine.operations).toEqual([]);
  await userEvent.keyboard("{Delete}");
  await userEvent.click(await screen.findByRole("radio", { name: /Chuyển vào thùng rác/ }));
  await userEvent.click(screen.getByRole("button", { name: "Xóa" }));
  await waitFor(() => expect(engine.operations).toEqual([{ action: "remove", ids: ["dl_1"], files: "trash" }]));
});

test("Control and A chooses everything that fits the filter, and Delete sends the filter and not the ids", async () => {
  serve([item(1), item(2)], 10_000);
  await focused("/downloads?filter=state:running");
  await userEvent.keyboard("{Control>}a{/Control}");
  expect(screen.getByText("Đã chọn tất cả 10.000")).toBeTruthy();
  expect(chosen()).toEqual(["file-1", "file-2"]);
  await userEvent.keyboard("{Delete}");
  expect(await screen.findByRole("dialog")).toHaveTextContent("Bạn sắp xóa tất cả 10.000 file khớp bộ lọc");
  await userEvent.keyboard("{Enter}");
  await waitFor(() => expect(engine.operations).toEqual([{ action: "remove", filter: "state:running", files: "keep" }]));
});

test("with a search word, all means the rows that are loaded", async () => {
  serve([item(1), item(2)], 10_000);
  await focused("/downloads?q=file");
  await userEvent.keyboard("{Control>}a{/Control}{Delete}{Enter}");
  await waitFor(() => expect(engine.operations).toEqual([{ action: "remove", ids: ["dl_1", "dl_2"], files: "keep" }]));
  expect(chosen()).toEqual([]);
});

test("with a search word, Control and A shows how many rows are chosen", async () => {
  serve([item(1), item(2)], 10_000);
  await focused("/downloads?q=file");
  await userEvent.keyboard("{Control>}a{/Control}");
  expect(screen.getByText("Đã chọn 2")).toBeTruthy();
});

test("Escape chooses none, Space chooses the row of the cursor and Shift and Space adds it to the choice", async () => {
  five();
  await focused();
  await userEvent.keyboard("{ArrowDown} ");
  expect(chosen()).toEqual(["file-1"]);
  await userEvent.keyboard("{ArrowDown}{ArrowDown}{Shift>} {/Shift}");
  expect(chosen()).toEqual(["file-1", "file-3"]);
  await userEvent.keyboard("{Escape}");
  expect(chosen()).toEqual([]);
  expect(current()).toEqual(["file-3"]);
});

test("Control and A and then Space takes one row out of everything", async () => {
  five();
  await focused();
  await userEvent.keyboard("{ArrowDown}{Control>}a{/Control} ");
  expect(chosen()).toEqual(["file-2", "file-3", "file-4", "file-5"]);
});

test("a space on a box is the box's own and the head box chooses all and none", async () => {
  five();
  await focused();
  fireEvent.keyDown(screen.getByRole("checkbox", { name: "Chọn file-2.iso" }), { key: " " });
  expect(chosen()).toEqual([]);
  await userEvent.click(screen.getByRole("checkbox", { name: "Chọn tất cả" }));
  expect(chosen()).toHaveLength(5);
  await userEvent.click(screen.getByRole("checkbox", { name: "Chọn tất cả" }));
  expect(chosen()).toEqual([]);
});

test("P pauses the choice when all of it goes, and starts it when not", async () => {
  serve([item(1), item(2, { state: "paused", desired_state: "paused" })]);
  await focused();
  await userEvent.keyboard("{ArrowDown}p");
  await waitFor(() => expect(engine.operations).toEqual([{ action: "pause", ids: ["dl_1"] }]));
  await userEvent.keyboard("{ArrowDown}P");
  await waitFor(() => expect(engine.operations[1]).toEqual({ action: "resume", ids: ["dl_2"] }));
  await userEvent.keyboard("{Control>}a{/Control}p");
  await waitFor(() => expect(engine.operations[2]).toEqual({ action: "resume", filter: "" }));
});

test("P that is refused is told with its code", async () => {
  five();
  engine.operating(() => replyProblem(422, "operation.invalid"));
  await focused();
  await userEvent.keyboard("{ArrowDown}p");
  expect(await screen.findByRole("alert")).toHaveTextContent("operation.invalid");
});

test("Shift and F10, or the menu key, open the menu of the row of the cursor", async () => {
  five();
  const router = await focused();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  expect(router.state.location.pathname).toBe("/downloads");
  await userEvent.keyboard("{ArrowDown}{ArrowDown}{Shift>}{F10}{/Shift}");
  expect(router.state.location.pathname).toBe("/downloads/dl_2/menu");
});

test("the menu key opens the menu too", async () => {
  five();
  const router = await focused();
  await userEvent.keyboard("{ArrowDown}{ContextMenu}");
  expect(router.state.location.pathname).toBe("/downloads/dl_1/menu");
});

test("with no choice and no cursor, P and Delete do nothing", async () => {
  five();
  await focused();
  await userEvent.keyboard("p{Delete}x");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(engine.operations).toEqual([]);
});
