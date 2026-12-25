// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { download, probe, replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

const views = routes.flatMap((route) => route.children ?? [route]);

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;
const opened = vi.fn();
const LINK = "https://get.videolan.org/vlc/3.0.21/win32/vlc-3.0.21-win64.exe";
const ADDRESS = `/downloads/add/duplicate?link=${encodeURIComponent(LINK)}`;
const BOTH = ["downloads.content", "me.preferences"];

function earlier(extra: Record<string, unknown> = {}) {
  engine.probing(() => replyJson(probe({ name: "vlc-3.0.21-win64.exe", size: 44_000_000, duplicate_of: "old1", exists: true, ...extra })));
}

beforeEach(() => {
  engine = startEngine();
  engine.lists.roots = [{ id: "r1", path: "/volume1/Phan mem", writable: true, default: true }];
  engine.lists.queues = [{ id: "q1", name: "Chính" }];
  engine.downloads.set("old1", download("old1", 1, { name: "vlc-3.0.21-win64.exe", state: "completed", finished_at: "2026-12-14T12:00:00Z" }));
  engine.setCapabilityList(BOTH);
  earlier();
  vi.stubGlobal("open", opened);
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:x" }));
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  opened.mockReset();
  globalThis.sessionStorage.clear();
});

const next = { path: "/downloads", element: <p>list</p> };

function open(address = ADDRESS) {
  const router = createMemoryRouter([next, ...views], { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const way = (name: string) => screen.getByRole("radio", { name: new RegExp(name) });
const go = () => screen.getByRole("button", { name: "Tiếp tục" });

async function ready(address = ADDRESS) {
  const router = open(address);
  await screen.findByText(/Đã tải xong ngày 14\/12, 44 MB/, undefined, { timeout: 3000 });
  return router;
}

test("AC1 the dialog shows the file and the three ways in the order and words of the picture", async () => {
  await ready();
  expect(screen.getByRole("dialog", { name: "File này đã có" })).toBeTruthy();
  expect(screen.getByText("vlc-3.0.21-win64.exe")).toBeTruthy();
  await waitFor(() => expect(screen.getAllByRole("radio")).toHaveLength(3));
  const radios = screen.getAllByRole("radio").map((r) => r.textContent);
  expect(radios).toEqual(["Mở file đã cóKhông tải lại", "Tải lại và thay file cũFile cũ vào thùng rác", "Tải thêm một bảnLưu thành vlc-3.0.21-win64 (2).exe"]);
  expect(screen.getByRole("checkbox", { name: "Làm như vậy với các file trùng khác" })).not.toBeChecked();
  expect(screen.getByRole("button", { name: "Tiếp tục" })).toBeEnabled();
});

test("AC2 opening the existing file is chosen and focused, and Tiếp tục sends no POST", async () => {
  const user = userEvent.setup();
  const router = await ready();
  await waitFor(() => expect(way("Mở file đã có")).toHaveFocus());
  expect(way("Mở file đã có")).toHaveAttribute("aria-checked", "true");
  await user.click(go());
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.contents).toEqual(["old1"]);
  expect(opened).toHaveBeenCalledWith("blob:x", "_blank", "noopener");
  expect(engine.created).toHaveLength(0);
});

test("replace and another copy send the draft with on_duplicate", async () => {
  const user = userEvent.setup();
  const router = await ready();
  await user.click(await screen.findByRole("radio", { name: /Tải lại và thay file cũ/ }));
  await user.click(go());
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created[0]?.body).toMatchObject({ url: LINK, draft: "dr_1", on_duplicate: "replace", target: { root: "r1" }, plan: { queue: "q1" } });
  cleanup();
  await ready();
  await user.click(await screen.findByRole("radio", { name: /Tải thêm một bản/ }));
  await user.click(go());
  await waitFor(() => expect(engine.created).toHaveLength(2));
  expect(engine.created[1]?.body).toMatchObject({ on_duplicate: "rename" });
});

test("without the capabilities the open way and the batch mark are hidden and replace is the default", async () => {
  engine.setCapabilityList([]);
  await ready();
  await waitFor(() => expect(screen.getAllByRole("radio")).toHaveLength(2));
  expect(screen.queryByRole("radio", { name: /Mở file đã có/ })).toBeNull();
  expect(screen.queryByRole("checkbox")).toBeNull();
  expect(way("Tải lại và thay file cũ")).toHaveAttribute("aria-checked", "true");
});

test("a file that only exists on disk has no earlier download to open; size and date may be unknown", async () => {
  earlier({ duplicate_of: null, size: null });
  open();
  await screen.findByText("chưa rõ dung lượng");
  await waitFor(() => expect(screen.getAllByRole("radio")).toHaveLength(2));
  expect(screen.queryByRole("radio", { name: /Mở file đã có/ })).toBeNull();
});

test("an earlier download that is not finished shows only its size", async () => {
  engine.downloads.set("old2", download("old2", 1, { state: "running", finished_at: null }));
  earlier({ duplicate_of: "old2" });
  open();
  await screen.findByText("44 MB", undefined, { timeout: 3000 });
});

test("the mark keeps the choice for the batch and the next dialog starts with it", async () => {
  const user = userEvent.setup();
  const router = await ready();
  await user.click(await screen.findByRole("radio", { name: /Tải thêm một bản/ }));
  await user.click(screen.getByRole("checkbox", { name: /Làm như vậy/ }));
  await user.click(go());
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(globalThis.sessionStorage.getItem("xd.duplicate.way")).toBe("rename");
  cleanup();
  await ready();
  expect(screen.getByRole("checkbox", { name: /Làm như vậy/ })).toBeChecked();
  await waitFor(() => expect(way("Tải thêm một bản")).toHaveAttribute("aria-checked", "true"));
  await user.click(screen.getByRole("checkbox", { name: /Làm như vậy/ }));
  await user.click(go());
  await waitFor(() => expect(globalThis.sessionStorage.getItem("xd.duplicate.way")).toBeNull());
});

test("a refused open or send shows its code and keeps the dialog", async () => {
  const user = userEvent.setup();
  engine.contentAnswers.push(404);
  const router = await ready();
  await user.click(go());
  expect(await screen.findByText(/Mã lỗi: test.404/)).toBeTruthy();
  expect(router.state.location.pathname).toBe("/downloads/add/duplicate");
  engine.creating(() => replyProblem(409, "file.exists"));
  await user.click(screen.getByRole("radio", { name: /Tải lại và thay file cũ/ }));
  await user.click(go());
  expect(await screen.findByText(/Mã lỗi: file.exists/)).toBeTruthy();
  expect(go()).toBeEnabled();
});

test("AC3 when the engine does not answer the message shows, actions stop and the choice stays", async () => {
  const user = userEvent.setup();
  await ready();
  await user.click(await screen.findByRole("radio", { name: /Tải thêm một bản/ }));
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(go()).toBeDisabled();
  expect(screen.getByRole("checkbox", { name: /Làm như vậy/ })).toBeDisabled();
  expect(screen.getByRole("radio", { name: /Tải thêm một bản/ })).toBeDisabled();
  expect(screen.getByRole("radio", { name: /Tải thêm một bản/ })).toHaveAttribute("aria-checked", "true");
  act(() => store.setConnection("open"));
  expect(screen.queryByText("Mất kết nối")).toBeNull();
  expect(go()).toBeEnabled();
});

test("while the link is checked, when it fails and without a link the dialog says so and cannot continue", async () => {
  engine.probing(() => replyProblem(502, "source.unreachable"));
  open();
  expect(await screen.findByText("Đang kiểm tra link…")).toBeTruthy();
  expect(go()).toBeDisabled();
  expect(await screen.findByText(/Mã lỗi: source.unreachable/, undefined, { timeout: 3000 })).toBeTruthy();
  cleanup();
  open("/downloads/add/duplicate");
  expect(await screen.findByRole("dialog", { name: "File này đã có" })).toBeTruthy();
  expect(go()).toBeDisabled();
  expect(engine.probes).toHaveLength(1);
});

test("closing the dialog goes back to the list", async () => {
  const user = userEvent.setup();
  const router = await ready();
  await user.click(screen.getByRole("button", { name: "Đóng" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("AC4 with a keyboard every control gets focus in reading order and axe reports nothing", async () => {
  const user = userEvent.setup();
  await ready();
  await waitFor(() => expect(screen.getAllByRole("radio")).toHaveLength(3));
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
  const order = ["Mở file đã có", "Tải lại và thay file cũ", "Tải thêm một bản", "Làm như vậy", "Tiếp tục"];
  let from = 0;
    const at = order.map((name) => (from = seen.findIndex((s, i) => i >= from && s.includes(name))));
  expect(at.every((i) => i >= 0)).toBe(true);
  expect(at).toEqual([...at].sort((a, b) => a - b));
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});
