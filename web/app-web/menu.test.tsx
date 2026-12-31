// @vitest-environment happy-dom
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { MantineProvider } from "@mantine/core";
import axe from "axe-core";
import { MemoryRouter, createMemoryRouter, RouterProvider } from "react-router";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Download } from "../data/store.ts";
import { store } from "../data/store.ts";
import { startEngine, stubRequest } from "../data/testkit.ts";
import { DownloadMenu, type Ask } from "../views/downloads/RowMenu.tsx";
import { Providers as Real } from "./providers.tsx";
import { full } from "./properties-model.test.ts";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;

beforeEach(() => {
  engine = startEngine();
  engine.lists.queues = [
    { id: "q1", name: "Chính" },
    { id: "q2", name: "Ban đêm" },
  ];
  engine.downloads.set("a", full({ name: "movie.mkv", state: "running", page_url: null }));
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  stubRequest();
  void store.apply({ kind: "removed", id: "a" });
});

// Without transitions the dropdown is there at once, as in a browser after 150 ms.
function Providers(p: { children?: ReactNode }) {
  return (
    <Real>
      <MantineProvider env="test">{p.children}</MantineProvider>
    </Real>
  );
}

const make = (extra: Partial<Download> = {}) =>
  full({ name: "movie.mkv", state: "running", page_url: "https://x.test/page", ...extra });

async function show(item: Download, can: string[] = [], onAsk?: (kind: Ask, item: Download) => void) {
  engine.setCapabilityList(can);
  await store.ensure("a");
  const props = onAsk === undefined ? {} : { onAsk };
  render(
    <Providers>
      <MemoryRouter initialEntries={["/downloads"]}>
        <DownloadMenu item={item} {...props} />
      </MemoryRouter>
    </Providers>,
  );
}

async function opened(item: Download, can: string[] = [], onAsk?: (kind: Ask, item: Download) => void) {
  await show(item, can, onAsk);
  const user = userEvent.setup();
  await waitFor(() => expect(engine.calls.some((c) => c.path === "/api/v1/queues")).toBe(true));
  await waitFor(() => expect(engine.calls.some((c) => c.path === "/api/v1/capabilities")).toBe(true));
  await user.click(await screen.findByRole("button", { name: "Thao tác khác: movie.mkv" }));
  await screen.findByRole("menu");
  return user;
}

const words = () => screen.getAllByRole("menuitem").map((n) => n.textContent);

test("AC1 a running download shows the items of the picture in its order and words", async () => {
  await opened(make(), ["system.open", "fleet.move"]);
  await screen.findByRole("menuitem", { name: "Ban đêm" });
  expect(words()).toEqual([
    "Xem chi tiết",
    "Đổi thiết lập",
    "Tạm dừng",
    "Chép link",
    "Mở trang nguồn",
    "Chuyển sang máy khác",
    "Chính",
    "Ban đêm",
    "Xóa",
  ]);
  expect(screen.getByText("Chuyển hàng đợi")).toBeTruthy();
});

test("AC1 a waiting download adds urgent, move and again as in the picture", async () => {
  await opened(make({ state: "queued" }), []);
  await screen.findByRole("menuitem", { name: "Ban đêm" });
  expect(words()).toEqual(["Xem chi tiết", "Tải gấp", "Đổi thiết lập", "Tạm dừng", "Chép link", "Mở trang nguồn", "Chuyển sang thư mục khác", "Chính", "Ban đêm", "Xóa"]);
});

test("AC2 a finished file shows only what applies, and no pause or urgent", async () => {
  await opened(make({ state: "completed" }), ["system.open"]);
  const names = words();
  expect(names).toEqual(expect.arrayContaining(["Mở", "Mở thư mục", "Chép link", "Tải lại từ đầu", "Xóa"]));
  expect(names).not.toContain("Tạm dừng");
  expect(names).not.toContain("Tải gấp");
  expect(names).not.toContain("Chuyển hàng đợi");
});

test("a finished file without system.open offers to download it here", async () => {
  await opened(make({ state: "completed", page_url: null }), []);
  expect(words()).toContain("Tải về máy này");
  expect(words()).not.toContain("Mở trang nguồn");
  expect(screen.queryByText("Chuyển hàng đợi")).toBeNull();
});

test("without queues the menu has no queue part", async () => {
  engine.lists.queues = [];
  await opened(make());
  expect(screen.queryByText("Chuyển hàng đợi")).toBeNull();
});

test("details and settings go to their routes", async () => {
  engine.setCapabilityList([]);
  const router = createMemoryRouter(
    [{ path: "*", element: <DownloadMenu item={make()} /> }],
    { initialEntries: ["/downloads"] },
  );
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Thao tác khác: movie.mkv" }));
  await user.click(await screen.findByRole("menuitem", { name: "Xem chi tiết" }));
  expect(router.state.location.pathname).toBe("/downloads/a/overview");
  await user.click(await screen.findByRole("button", { name: "Thao tác khác: movie.mkv" }));
  await user.click(await screen.findByRole("menuitem", { name: "Đổi thiết lập" }));
  expect(router.state.location.pathname).toBe("/downloads/a/settings");
});

test("urgent sets priority 1 and keeps the rest of the plan", async () => {
  const user = await opened(make({ state: "queued" }));
  await user.click(screen.getByRole("menuitem", { name: "Tải gấp" }));
  await waitFor(() => expect(engine.patches).toHaveLength(1));
  expect(engine.patches[0]).toMatchObject({ id: "a", body: { plan: { queue: "q1", priority: 1 } } });
});

test("pause and resume send only the wanted state", async () => {
  const user = await opened(make());
  await user.click(screen.getByRole("menuitem", { name: "Tạm dừng" }));
  await waitFor(() => expect(engine.patches).toHaveLength(1));
  expect(engine.patches[0]?.body).toEqual({ desired_state: "paused" });
  cleanup();
  const again = await opened(make({ state: "paused" }));
  await again.click(screen.getByRole("menuitem", { name: "Tiếp tục" }));
  await waitFor(() => expect(engine.patches).toHaveLength(2));
  expect(engine.patches[1]?.body).toEqual({ desired_state: "running" });
});

test("a queue item moves the download to that queue", async () => {
  const user = await opened(make());
  await user.click(await screen.findByRole("menuitem", { name: "Ban đêm" }));
  await waitFor(() => expect(engine.patches).toHaveLength(1));
  expect(engine.patches[0]?.body).toMatchObject({ plan: { queue: "q2" } });
});

test("a newer download on the engine is reported, not overwritten", async () => {
  engine.patchAnswers.push(412);
  const user = await opened(make());
  await user.click(screen.getByRole("menuitem", { name: "Tạm dừng" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("revision.old");
});

test("an engine error shows its code and the next success clears it", async () => {
  engine.patchAnswers.push(422);
  const user = await opened(make());
  await user.click(screen.getByRole("menuitem", { name: "Tạm dừng" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Chưa làm được. Mã lỗi: test.422");
  await user.click(screen.getByRole("button", { name: "Thao tác khác: movie.mkv" }));
  await user.click(await screen.findByRole("menuitem", { name: "Tạm dừng" }));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
});

test("open and open folder ask the engine to open them", async () => {
  const user = await opened(make({ state: "completed" }), ["system.open"]);
  await user.click(screen.getByRole("menuitem", { name: "Mở thư mục" }));
  await waitFor(() => expect(engine.openings).toHaveLength(1));
  await user.click(screen.getByRole("button", { name: "Thao tác khác: movie.mkv" }));
  await user.click(await screen.findByRole("menuitem", { name: "Mở" }));
  await waitFor(() => expect(engine.openings).toHaveLength(2));
  expect(engine.openings.map((o) => o.body)).toEqual([{ what: "folder" }, { what: "file" }]);
});

test("a refused opening shows the code", async () => {
  engine.openingAnswers.push(403);
  const user = await opened(make({ state: "completed" }), ["system.open"]);
  await user.click(screen.getByRole("menuitem", { name: "Mở" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("test.403");
});

test("download again posts the same link with replace", async () => {
  const user = await opened(make({ state: "completed" }), ["system.open"]);
  await user.click(screen.getByRole("menuitem", { name: "Tải lại từ đầu" }));
  await waitFor(() => expect(engine.created).toHaveLength(1));
  expect(engine.created[0]?.body).toMatchObject({ url: "https://x.test/f.iso", on_duplicate: "replace" });
});

test("copy link writes the link to the clipboard", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  const user = await opened(make());
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  await user.click(screen.getByRole("menuitem", { name: "Chép link" }));
  await waitFor(() => expect(writeText).toHaveBeenCalledWith("https://x.test/f.iso"));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a clipboard that refuses is reported", async () => {
  const writeText = vi.fn().mockRejectedValue(new Error("no"));
  const user = await opened(make());
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  await user.click(screen.getByRole("menuitem", { name: "Chép link" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("clipboard.denied");
});

test("the source page and the file of this computer open in a new tab without opener", async () => {
  const open = vi.spyOn(window, "open").mockReturnValue(null);
  const user = await opened(make({ state: "completed" }), []);
  await user.click(screen.getByRole("menuitem", { name: "Mở trang nguồn" }));
  expect(open).toHaveBeenLastCalledWith("https://x.test/page", "_blank", "noopener");
  await user.click(screen.getByRole("button", { name: "Thao tác khác: movie.mkv" }));
  await user.click(await screen.findByRole("menuitem", { name: "Tải về máy này" }));
  expect(open).toHaveBeenLastCalledWith("/api/v1/downloads/a/content", "_blank", "noopener");
  open.mockRestore();
});

test("folder, device and remove are handed to their own views", async () => {
  const asked: [Ask, string][] = [];
  const user = await opened(make({ state: "failed" }), ["fleet.move"], (kind, item) => void asked.push([kind, item.id]));
  await user.click(screen.getByRole("menuitem", { name: "Chuyển sang thư mục khác" }));
  await user.click(screen.getByRole("button", { name: "Thao tác khác: movie.mkv" }));
  await user.click(await screen.findByRole("menuitem", { name: "Chuyển sang máy khác" }));
  await user.click(screen.getByRole("button", { name: "Thao tác khác: movie.mkv" }));
  await user.click(await screen.findByRole("menuitem", { name: "Xóa" }));
  expect(asked).toEqual([["move", "a"], ["send", "a"], ["remove", "a"]]);
});

test("without a listener, choosing remove does nothing and shows no fault", async () => {
  const user = await opened(make());
  await user.click(screen.getByRole("menuitem", { name: "Xóa" }));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("AC3 when the engine stops the message shows and every action is off", async () => {
  const user = await opened(make());
  store.setConnection("engine_stopped");
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  for (const item of within(screen.getByRole("menu")).getAllByRole("menuitem")) {
    expect(item).toHaveAttribute("data-disabled", "true");
  }
  await user.click(screen.getByRole("menuitem", { name: "Tạm dừng" }));
  expect(engine.patches).toHaveLength(0);
});

test("AC4 with a keyboard every item gets a visible focus and axe reports nothing", async () => {
  await show(make({ state: "queued" }));
  const user = userEvent.setup();
  await waitFor(() => expect(engine.calls.some((c) => c.path === "/api/v1/queues")).toBe(true));
  await user.tab();
  const button = screen.getByRole("button", { name: "Thao tác khác: movie.mkv" });
  expect(button).toHaveFocus();
  await user.keyboard("{Enter}");
  const first = await screen.findByRole("menuitem", { name: "Xem chi tiết" });
  await waitFor(() => expect(first).toHaveFocus());
  const order: string[] = [];
  for (let step = 0; step < 4; step += 1) {
    order.push(document.activeElement?.textContent ?? "");
    await user.keyboard("{ArrowDown}");
  }
  expect(order).toEqual(["Xem chi tiết", "Tải gấp", "Đổi thiết lập", "Tạm dừng"]);
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false }, region: { enabled: false } } });
  expect(result.violations).toEqual([]);
  await user.keyboard("{Escape}");
  await waitFor(() => expect(button).toHaveFocus());
});

test("the address /downloads/:id/menu opens the menu of that download", async () => {
  const router = createMemoryRouter(routes, { initialEntries: ["/downloads/a/menu"] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  expect(await screen.findByRole("menu")).toBeTruthy();
});

test("the address of an unknown download shows nothing", async () => {
  const router = createMemoryRouter(routes, { initialEntries: ["/downloads/gone/menu"] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  await waitFor(() => expect(engine.calls.some((c) => c.path === "/api/v1/downloads/gone")).toBe(true));
  expect(screen.queryByRole("menu")).toBeNull();
  expect(screen.queryByRole("button", { name: /Thao tác khác/ })).toBeNull();
});

test("AC1 a download held for a human check has 'Mở để xác minh' first in its menu", async () => {
  await opened(make({ state: "held", hold: { code: "source.human_check", values: {} } }));
  expect(words()[0]).toBe("Mở để xác minh");
});

test("AC2 with no extension the item tells the user to install or open it", async () => {
  const user = await opened(make({ state: "held", hold: { code: "source.human_check", values: {} } }));
  await user.click(await screen.findByRole("menuitem", { name: "Mở để xác minh" }));
  expect((await screen.findByRole("status", {}, { timeout: 4000 })).textContent).toContain("Hãy cài hoặc mở tiện ích");
});

test("with the extension connected the item shows no notice", async () => {
  const hear = (event: MessageEvent) => {
    const row = event.data as { channel?: string; downloadId?: string };
    if (row.channel === "xdownloader-page") {
      const data = { channel: "xdownloader-extension", type: "verify-human-check", downloadId: row.downloadId };
      window.dispatchEvent(new MessageEvent("message", { data, source: window }));
    }
  };
  window.addEventListener("message", hear);
  const user = await opened(make({ state: "held", hold: { code: "source.human_check", values: {} } }));
  await user.click(await screen.findByRole("menuitem", { name: "Mở để xác minh" }));
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  expect(screen.queryByRole("status")).toBeNull();
  window.removeEventListener("message", hear);
});
