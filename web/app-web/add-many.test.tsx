// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { probe, replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { store } from "../data/store.ts";
import { Providers } from "./providers.tsx";
import { AddMany } from "../views/add/AddMany.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

let engine: ReturnType<typeof startEngine>;

beforeEach(() => {
  engine = startEngine();
  engine.lists.roots = [{ id: "r1", path: "/downloads", writable: true, default: true }];
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function open(address = "/downloads/add/many") {
  const router = createMemoryRouter([
    { path: "/downloads/add/many", element: <AddMany /> },
    { path: "/downloads", element: <p>downloads</p> },
  ], { initialEntries: [address] });
  render(<Providers><RouterProvider router={router} /></Providers>);
  return router;
}

const dialog = () => screen.findByRole("dialog", { name: "Thêm hàng loạt" });
const list = () => screen.getByRole("textbox", { name: "Mỗi dòng một link" });

test("AC1 V23 shows its three input modes, grouping, name pattern, and live check controls", async () => {
  open("/downloads/add/many?sample=1");
  await dialog();

  expect(screen.getByRole("tab", { name: "Danh sách link" })).toBeTruthy();
  expect(screen.getByRole("tab", { name: "Theo số thứ tự" })).toBeTruthy();
  expect(screen.getByRole("tab", { name: "Từ file" })).toBeTruthy();
  expect(list()).toHaveValue("https://nodejs.org/dist/v24.11.0/node-v24.11.0-x64.msi\nhttps://get.videolan.org/vlc/3.0.21/win64/vlc-3.0.21-win64.exe");
  expect(screen.getByRole("switch", { name: /Gom thành một gói/ })).toBeChecked();
  expect(screen.getByRole("textbox", { name: "Đặt tên theo mẫu" })).toHaveValue("anh-{số}");
  expect(screen.getByRole("button", { name: "Thêm tất cả" })).toBeEnabled();
});

test("the dialog close button returns to downloads", async () => {
  const user = userEvent.setup();
  const router = open();
  await dialog();
  await user.click(screen.getByRole("button", { name: "Đóng" }));

  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("a link sent from AddOne opens in the editable batch list", async () => {
  open("/downloads/add/many?link=https%3A%2F%2Fexample.test%2Ffrom-one.zip");
  await dialog();

  expect(list()).toHaveValue("https://example.test/from-one.zip");
});

test("AC2 names invalid pasted line numbers and adds the remaining 197 links", async () => {
  const user = userEvent.setup();
  const router = open();
  await dialog();
  const bad = new Set([12, 40, 99]);
  const pasted = Array.from({ length: 200 }, (_, index) => bad.has(index + 1) ? "not a link" : `https://example.test/file-${index + 1}.zip`).join("\n");
  fireEvent.change(list(), { target: { value: pasted } });
  expect(list()).toHaveValue(pasted);
  const description = document.getElementById(list().getAttribute("aria-describedby") ?? "");
  expect(description?.textContent).toContain("Dòng 12, 40, 99 không phải link hợp lệ");
  expect(screen.getByRole("button", { name: "Thêm 197 link" })).toBeEnabled();
  await user.click(screen.getByRole("switch", { name: /Gom thành một gói/ }));
  await user.click(screen.getByRole("button", { name: "Thêm 197 link" }));

  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.operations).toHaveLength(1);
  expect(engine.operations[0]?.links).toHaveLength(197);
  expect((engine.operations[0]?.links as { url: string }[]).some((link) => link.url === "not a link")).toBe(false);
});

test("numbered patterns expand into named downloads in one operation", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  await user.click(screen.getByRole("tab", { name: "Theo số thứ tự" }));
  const pattern = screen.getByRole("textbox", { name: "Mẫu link" });
  await user.clear(pattern);
  fireEvent.change(pattern, { target: { value: "https://example.test/image[001-003].jpg" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Đặt tên theo mẫu" }), { target: { value: "anh-{số}" } });
  expect(screen.getByText("3 link sẽ được thêm")).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  await waitFor(() => expect(engine.operations).toHaveLength(1));
  expect(engine.operations[0]?.links).toEqual([
    { url: "https://example.test/image001.jpg", group: "gr_1", target: { root: "r1", folder: "", name: "anh-1" } },
    { url: "https://example.test/image002.jpg", group: "gr_1", target: { root: "r1", folder: "", name: "anh-2" } },
    { url: "https://example.test/image003.jpg", group: "gr_1", target: { root: "r1", folder: "", name: "anh-3" } },
  ]);
});

test("the file tab reads a text list in the browser", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  await user.click(screen.getByRole("tab", { name: "Từ file" }));
  const file = new File(["https://example.test/a.zip\nhttps://example.test/b.zip"], "links.txt", { type: "text/plain" });
  await user.upload(screen.getByLabelText("Chọn file danh sách"), file);
  await user.click(screen.getByRole("tab", { name: "Danh sách link" }));

  expect(list()).toHaveValue("https://example.test/a.zip\nhttps://example.test/b.zip");
  expect(screen.getByRole("button", { name: "Thêm tất cả" })).toBeEnabled();
});

test("cancelling the file picker leaves the current text unchanged", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  fireEvent.change(list(), { target: { value: "https://example.test/keep.zip" } });
  await user.click(screen.getByRole("tab", { name: "Từ file" }));
  fireEvent.change(screen.getByLabelText("Chọn file danh sách"), { target: { files: [] } });
  await user.click(screen.getByRole("tab", { name: "Danh sách link" }));

  expect(screen.queryByRole("alert")).toBeNull();
  expect(list()).toHaveValue("https://example.test/keep.zip");
});

test("a file read error is announced without losing the current list", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  fireEvent.change(list(), { target: { value: "https://example.test/keep.zip" } });
  await user.click(screen.getByRole("tab", { name: "Từ file" }));
  const file = new File(["ignored"], "broken.txt", { type: "text/plain" });
  Object.defineProperty(file, "text", { value: async () => { throw new Error("read failed"); } });
  fireEvent.change(screen.getByLabelText("Chọn file danh sách"), { target: { files: [file] } });

  expect(await screen.findByRole("alert")).toHaveTextContent("Không đọc được file này.");
  await user.click(screen.getByRole("tab", { name: "Danh sách link" }));
  expect(list()).toHaveValue("https://example.test/keep.zip");
});

test("live check keeps unknown links, skips dead links, and names the failed line", async () => {
  const user = userEvent.setup();
  const router = open();
  await dialog();
  const realFetch = globalThis.fetch;
  vi.stubGlobal("fetch", async (request: Request) => {
    if (new URL(request.url).pathname === "/api/v1/link-checks") {
      return replyJson([
        { link: "https://example.test/dead.zip", alive: false, size: null, code: "source.unreachable" },
        { link: "https://example.test/unknown.zip", alive: null, size: null, code: null },
      ]);
    }
    return realFetch(request);
  });
  fireEvent.change(list(), { target: { value: "https://example.test/dead.zip\nhttps://example.test/unknown.zip" } });
  await user.click(screen.getByRole("switch", { name: /Gom thành một gói/ }));
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  expect(await screen.findByText("Dòng 1: source.unreachable")).toBeTruthy();
  expect(router.state.location.pathname).toBe("/downloads/add/many");
  expect(engine.created[0]?.body.url).toBe("https://example.test/unknown.zip");
});

test("when all links are dead, it reports lines and does not create a group", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  engine.checking(() => replyJson([
    { link: "https://example.test/dead.zip", alive: false, size: null, code: null },
  ]));
  fireEvent.change(list(), { target: { value: "https://example.test/dead.zip" } });
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  expect(await screen.findByText("Dòng 1: source.unreachable")).toBeTruthy();
  expect(engine.groups).toHaveLength(0);
  expect(engine.operations).toHaveLength(0);
});

test("a probe reports an engine duplicate before the add and keeps the remaining link", async () => {
  const user = userEvent.setup();
  const router = open();
  await dialog();
  engine.probing((body) => replyJson(probe({ duplicate_of: String(body.url).endsWith("old-1.zip") ? "dl_1" : null, exists: String(body.url).endsWith("old-2.zip") })));
  fireEvent.change(list(), { target: { value: "https://example.test/old-1.zip\nhttps://example.test/old-2.zip\nhttps://example.test/new.zip" } });

  await waitFor(() => expect(engine.probes).toHaveLength(3), { timeout: 3000 });
  const description = document.getElementById(list().getAttribute("aria-describedby") ?? "");
  expect(description?.textContent).toContain("Link trùng ở dòng 1, 2 đã được bỏ qua");
  fireEvent.change(list(), { target: { value: "https://example.test/old-1.zip\nhttps://example.test/new.zip" } });
  await waitFor(() => expect(engine.probes).toHaveLength(5), { timeout: 3000 });
  expect(description?.textContent).toContain("Link trùng ở dòng 1 đã được bỏ qua");
  expect(description?.textContent).toContain("1 link hợp lệ, 1 link trùng");
  expect(screen.getByRole("button", { name: "Thêm 1 link" })).toBeEnabled();
  await user.click(screen.getByRole("button", { name: "Thêm 1 link" }));

  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.operations[0]?.links).toEqual([{ url: "https://example.test/new.zip", draft: "dr_1", group: "gr_1" }]);
});

test("one ungrouped link uses POST downloads and keeps its idempotency key", async () => {
  const user = userEvent.setup();
  const router = open();
  await dialog();
  fireEvent.change(list(), { target: { value: "https://example.test/one.zip" } });
  await user.click(screen.getByRole("switch", { name: /Gom thành một gói/ }));
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created).toHaveLength(1);
  expect(engine.created[0]?.body.url).toBe("https://example.test/one.zip");
  expect(engine.created[0]?.key).toMatch(/^[0-9a-f-]{36}$/);
});

test("a partial operation names the failed line and keeps successful links accepted", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  engine.operating(() => replyJson({
    id: "op_1",
    state: "done",
    total: 4,
    results: [
      { id: "dl_1", ok: true, problem: null },
      { id: "#1", ok: false, problem: { type: "x", status: 403, code: "gate.denied", values: {} } },
      { id: "#2", ok: false, problem: null },
      { id: "dl_4", ok: true, problem: null },
    ],
    undo_until: null,
  }, 202));
  fireEvent.change(list(), { target: { value: "https://example.test/a.zip\nhttps://example.test/b.zip\nhttps://example.test/c.zip\nhttps://example.test/d.zip" } });
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  expect(await screen.findByText("Dòng 2: gate.denied")).toBeTruthy();
  expect(screen.getByText("Dòng 3: operation.failed")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Thêm tất cả" })).toBeEnabled();
  expect(engine.groups).toEqual([{ name: "example.test" }]);
  expect(engine.operations[0]?.links).toHaveLength(4);

  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));
  await waitFor(() => expect(engine.operations).toHaveLength(2));
  expect(engine.groups).toHaveLength(1);
  expect(engine.operations[1]?.links).toMatchObject([
    { url: "https://example.test/b.zip", group: "gr_1" },
    { url: "https://example.test/c.zip", group: "gr_1" },
  ]);
});

test("one ungrouped link reports a download API failure", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  engine.creating(() => replyProblem(502, "source.unreachable"));
  fireEvent.change(list(), { target: { value: "https://example.test/a.zip" } });
  await user.click(screen.getByRole("switch", { name: /Gom thành một gói/ }));
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  expect(await screen.findByText("Không thêm được. Mã lỗi: source.unreachable")).toBeTruthy();
  expect(list()).toHaveValue("https://example.test/a.zip");
});

test("a group API failure keeps the editable list", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  engine.grouping(() => replyProblem(403, "access.denied"));
  fireEvent.change(list(), { target: { value: "https://example.test/a.zip" } });
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  expect(await screen.findByText("Không thêm được. Mã lỗi: access.denied")).toBeTruthy();
  expect(list()).toHaveValue("https://example.test/a.zip");
  expect(engine.operations).toHaveLength(0);
});

test("an add operation API failure keeps the list and shows its error", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  engine.operating(() => replyProblem(422, "operation.invalid"));
  fireEvent.change(list(), { target: { value: "https://example.test/a.zip\nhttps://example.test/b.zip" } });
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  expect(await screen.findByText("Không thêm được. Mã lỗi: operation.invalid")).toBeTruthy();
  expect(list()).toHaveValue("https://example.test/a.zip\nhttps://example.test/b.zip");
});

test("turning off live checks submits the links without a link-check request", async () => {
  const user = userEvent.setup();
  const router = open();
  await dialog();
  fireEvent.change(list(), { target: { value: "https://example.test/a.zip" } });
  await user.click(screen.getByRole("switch", { name: /Gom thành một gói/ }));
  await user.click(screen.getByRole("switch", { name: /Kiểm link còn sống/ }));
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.linkChecks).toHaveLength(0);
  expect(engine.created).toHaveLength(1);
});

test("a link-check API failure keeps the editable list", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  engine.checking(() => replyProblem(502, "source.unreachable"));
  fireEvent.change(list(), { target: { value: "https://example.test/a.zip" } });
  await user.click(screen.getByRole("button", { name: "Thêm tất cả" }));

  expect(await screen.findByText("Không thêm được. Mã lỗi: source.unreachable")).toBeTruthy();
  expect(list()).toHaveValue("https://example.test/a.zip");
  expect(engine.groups).toHaveLength(0);
  expect(engine.operations).toHaveLength(0);
});

test("AC2 typing file[1-3].zip pattern in V23 previews 3 links", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  await user.click(screen.getByRole("tab", { name: "Theo số thứ tự" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Mẫu link" }), { target: { value: "https://example.test/file[1-3].zip" } });

  const panel = screen.getByRole("tabpanel", { name: "Theo số thứ tự" });
  expect(within(panel).getByText("3 link sẽ được thêm")).toBeTruthy();
  expect(within(panel).getByLabelText("Theo số thứ tự").textContent).toBe(
    "https://example.test/file1.zip\nhttps://example.test/file2.zip\nhttps://example.test/file3.zip",
  );
  expect(screen.getByRole("button", { name: "Thêm tất cả" })).toBeEnabled();
});

test("AC2 a wrong pattern in V23 marks the line invalid and disables adding", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  await user.click(screen.getByRole("tab", { name: "Theo số thứ tự" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Mẫu link" }), { target: { value: "https://example.test/file[3-1].zip" } });

  const panel = screen.getByRole("tabpanel", { name: "Theo số thứ tự" });
  expect(within(panel).getByText(/0 link sẽ được thêm/).textContent).toContain("Dòng 1 không phải link hợp lệ");
  expect(within(panel).queryByLabelText("Theo số thứ tự")).toBeNull();
  expect(screen.getByRole("button", { name: "Thêm 0 link" })).toBeDisabled();

  await user.click(screen.getByRole("tab", { name: "Danh sách link" }));
  fireEvent.change(list(), { target: { value: "https://example.test/good.zip\nhttps://example.test/file[z-a].zip" } });
  const description = document.getElementById(list().getAttribute("aria-describedby") ?? "");
  expect(description?.textContent).toContain("1 link hợp lệ, 0 link trùng");
  expect(description?.textContent).toContain("Dòng 2 không phải link hợp lệ");
  expect(screen.getByRole("button", { name: "Thêm 1 link" })).toBeEnabled();
});

test("AC2 the numbered pattern tab blocks an expansion above the engine limit", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  await user.click(screen.getByRole("tab", { name: "Theo số thứ tự" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Mẫu link" }), { target: { value: "https://example.test/file[1-10001].zip" } });

  const panel = screen.getByRole("tabpanel", { name: "Theo số thứ tự" });
  expect(within(panel).getByText(/0 link sẽ được thêm/).textContent).toContain("Mẫu tạo quá 10.000 link. Hãy chia danh sách.");
  expect(screen.getByRole("button", { name: "Thêm 0 link" })).toBeDisabled();
});

test("AC3 offline disables actions and keeps the pasted text", async () => {
  const user = userEvent.setup();
  open();
  await dialog();
  fireEvent.change(list(), { target: { value: "https://example.test/a.zip" } });
  act(() => store.setConnection("engine_stopped"));

  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(list()).toHaveValue("https://example.test/a.zip");
  expect(list()).toBeDisabled();
  expect(screen.getByRole("button", { name: "Thêm tất cả" })).toBeDisabled();
});

test("AC4 keyboard navigation and real axe WCAG 2.2 AA checks have no faults", async () => {
  const user = userEvent.setup();
  open("/downloads/add/many?sample=1");
  const current = await dialog();
  const seen: string[] = [];
  for (let index = 0; index < 12; index += 1) {
    await user.tab();
    const active = document.activeElement as HTMLInputElement;
    seen.push(active.getAttribute("aria-label") ?? active.labels?.[0]?.textContent ?? active.textContent ?? "");
  }
  expect(seen.some((label) => label.includes("Danh sách link"))).toBe(true);
  expect(seen.some((label) => label.includes("Mỗi dòng một link"))).toBe(true);
  expect(seen.some((label) => label.includes("Gom thành một gói"))).toBe(true);
  expect(seen.some((label) => label.includes("Thêm tất cả"))).toBe(true);
  const result = await axe.run(document.body, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] } });
  expect(result.violations.map((violation) => violation.id)).toEqual([]);
  expect(within(current).getByRole("textbox", { name: "Mỗi dòng một link" })).toBeTruthy();
});
