// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider, useLocation, useOutletContext } from "react-router";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { replyJson, replyProblem, stubRequest } from "../data/testkit.ts";
import { AppFrame } from "./AppFrame.tsx";
import { pages as table, type PageEntry } from "./pages.ts";

const retry = vi.fn();
const handlers = new Set<() => void>();
vi.mock("../data/events.ts", () => ({
  getClient: () => ({ start: () => () => undefined, retry }),
  subscribe: (_kinds: string[], fn: () => void) => {
    handlers.add(fn);
    return () => void handlers.delete(fn);
  },
}));

const counts = { all: 12, running: 3, queued: 4, paused: 1, completed: 4, attention: 2 };
const prefs = { language: "vi", theme: "light", text_size: "normal", speed_unit: "MB/s", mode: "simple", columns: [], toolbar: [], sound: true, ask_before_adding: true, notify_when_done: true, ask_before_removing: true };
const caps = { version: "1", api: "v1", modules: [], capabilities: ["fleet"], conflicts: [], local: true, user: { name: "a", role: "admin" } };

type Seen = { method: string; path: string; search: string; headers: Headers; body: unknown };
let seen: Seen[];
let routes: Record<string, (request: Seen) => Response>;
let summaryAnswer: () => Response;

function engine() {
  routes = {
    "GET /api/v1/summary": () => summaryAnswer(),
    "GET /api/v1/capabilities": () => replyJson(caps),
    "GET /api/v1/saved-filters": () =>
      replyJson([
        { id: "f1", name: "Từ Blender", filter: "site:blender", pinned: true },
        { id: "f2", name: "Không ghim", filter: "x", pinned: false },
      ]),
    "GET /api/v1/me/preferences": () => replyJson(prefs),
    "PATCH /api/v1/me/preferences": (r) => replyJson({ ...prefs, ...(r.body as object) }),
    "GET /api/v1/modules": () => replyJson([{ id: "core", name: "Core", enabled: true, state: "running", needs: [], failure: null }]),
    "GET /api/v1/modules/core/settings": () => replyJson({ schema: {}, value: { bytes_per_sec: null, speed_presets: [1_000_000, 5_000_000, null] } }),
    "PATCH /api/v1/modules/core/settings": () => replyJson({ value: {} }),
    "POST /api/v1/operations": () => replyJson({ id: "op", state: "running", total: 0, results: [], undo_until: null }, 202),
  };
}

stubRequest();

beforeEach(() => {
  seen = [];
  handlers.clear();
  retry.mockClear();
  store.setConnection("open");
  summaryAnswer = () => replyJson({ bytes_per_sec: 2_500_000, counts });
  engine();
  vi.stubGlobal("fetch", async (request: Request) => {
    const url = new URL(request.url);
    const text = await request.text();
    const entry = { method: request.method, path: url.pathname, search: url.search, headers: request.headers, body: text === "" ? undefined : JSON.parse(text) };
    seen.push(entry);
    const route = routes[`${entry.method} ${entry.path}`];
    if (route === undefined) {
      throw new TypeError("no answer");
    }
    return route(entry);
  });
});

afterEach(() => {
  cleanup();
  table.length = 0;
});

function Mode() {
  return <output data-testid="mode">{useOutletContext<{ mode: string }>().mode}</output>;
}

function Where() {
  const at = useLocation();
  return <output data-testid="where">{at.pathname + at.search}</output>;
}

function open(address = "/downloads", pages: PageEntry[] = [], mode: "vi" | "en" = "vi") {
  table.push(...pages);
  const router = createMemoryRouter(
    [
      {
        element: <AppFrame />,
        children: [
          { path: "/downloads", element: <><Where /><Mode /><input aria-label="typed" /></> },
          { path: "/downloads/add", element: <Where /> },
          ...pages.map((p) => ({ path: p.path, element: <Where /> })),
        ],
      },
    ],
    { initialEntries: [address] },
  );
  const view = render(
    <LanguageProvider language={mode}>
      <RouterProvider router={router} />
    </LanguageProvider>,
  );
  return { router, ...view };
}

const where = () => screen.getByTestId("where").textContent;
const side = () => screen.getByRole("navigation", { name: "Menu chính" });
const known = async () => void (await screen.findByText("12"));

test("AC1 the frame has the brand, the engine, the speed, the side list and the two buttons", async () => {
  open();
  await known();
  expect(screen.getByText("xDownloader")).toBeInTheDocument();
  expect(screen.getByText("Engine đang chạy")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /Tốc độ: 2,5 MB\/s/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Thêm link" })).toBeEnabled();
  expect(screen.getByRole("button", { name: "Dừng tất cả" })).toBeEnabled();
  const names = within(side()).getAllByRole("button").map((b) => b.textContent);
  expect(names.slice(0, 6)).toEqual(["Tất cả12", "Đang tải3", "Đang chờ4", "Tạm dừng1", "Hoàn tất4", "Cần xem2"]);
  expect(screen.getByRole("button", { name: "Tất cả 12" })).toHaveAttribute("aria-current", "page");
});

test("AC2 while the counts are unknown no number is drawn in the side list", async () => {
  summaryAnswer = () => replyProblem(500);
  open();
  await waitFor(() => expect(seen.some((s) => s.path === "/api/v1/summary")).toBe(true));
  expect(side().textContent).not.toMatch(/\d/);
  expect(screen.queryByRole("button", { name: /Tốc độ/ })).toBeNull();
  expect(screen.getByRole("button", { name: "Dừng tất cả" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Thêm link" })).toBeEnabled();
});

test("Dừng tất cả is off when nothing runs or waits", async () => {
  summaryAnswer = () => replyJson({ bytes_per_sec: 0, counts: { ...counts, running: 0, queued: 0 } });
  open();
  await screen.findByText("12");
  expect(screen.getByRole("button", { name: "Dừng tất cả" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Thêm link" })).toBeEnabled();
});

test("AC3 a lost connection shows the banner and locks every button except Nối lại ngay", async () => {
  open();
  await known();
  act(() => store.setConnection("engine_stopped"));
  expect(screen.getByRole("alert")).toHaveTextContent("Mất kết nối");
  expect(screen.getByText("Engine không trả lời")).toBeInTheDocument();
  const open_ = screen.getAllByRole("button").filter((b) => !(b as HTMLButtonElement).disabled);
  expect(open_.map((b) => b.textContent)).toEqual(["Nối lại ngay"]);
  await userEvent.click(screen.getByRole("button", { name: "Nối lại ngay" }));
  expect(retry).toHaveBeenCalledTimes(1);
});

test("AC4 what the user typed stays when the engine stops", async () => {
  open();
  await known();
  await userEvent.type(screen.getByLabelText("typed"), "https://example.com/a");
  act(() => store.setConnection("engine_stopped"));
  expect(screen.getByLabelText("typed")).toHaveValue("https://example.com/a");
  act(() => store.setConnection("open"));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByLabelText("typed")).toHaveValue("https://example.com/a");
});

test("AC5 Tab reaches every control in reading order and axe finds no fault", async () => {
  const { container } = open();
  await known();
  const order: string[] = [];
  for (let i = 0; i < 18; i += 1) {
    await userEvent.tab();
    const focus = document.activeElement as HTMLElement;
    order.push(focus.getAttribute("aria-label") ?? focus.textContent ?? "");
  }
  expect(order.slice(0, 4)).toEqual(["Mở menu", expect.stringContaining("Tốc độ"), "Đóng menu", "Tất cả12"]);
  expect(order).toContain("Thêm link");
  expect(order).toContain("Dừng tất cả");
  const result = await axe.run(container, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});

test("Thêm link opens the add view", async () => {
  open();
  await known();
  await userEvent.click(screen.getByRole("button", { name: "Thêm link" }));
  expect(where()).toBe("/downloads/add");
});

test("Dừng tất cả sends one pause with an empty filter", async () => {
  open();
  await known();
  await userEvent.click(screen.getByRole("button", { name: "Dừng tất cả" }));
  const post = seen.find((s) => s.method === "POST");
  expect(post?.body).toEqual({ action: "pause", filter: "" });
  expect(screen.queryByText(/Không dừng được/)).toBeNull();
});

test("a refused Dừng tất cả says why and the next try clears it", async () => {
  open();
  await known();
  routes["POST /api/v1/operations"] = () => replyProblem(422, "operation.invalid");
  await userEvent.click(screen.getByRole("button", { name: "Dừng tất cả" }));
  expect(await screen.findByText("Không dừng được. Mã lỗi: operation.invalid")).toBeInTheDocument();
  routes["POST /api/v1/operations"] = () => replyJson({}, 202);
  await userEvent.click(screen.getByRole("button", { name: "Dừng tất cả" }));
  await waitFor(() => expect(screen.queryByText(/Không dừng được/)).toBeNull());
});

test("a state of the side list opens the list with that state and shows it as open", async () => {
  open();
  await known();
  await userEvent.click(screen.getByRole("button", { name: "Đang tải 3" }));
  expect(where()).toBe("/downloads?state=running");
  expect(screen.getByRole("button", { name: "Đang tải 3" })).toHaveAttribute("aria-current", "page");
});

test("only the pinned saved filters are listed, and one opens the list", async () => {
  open();
  await userEvent.click(await screen.findByRole("button", { name: "Từ Blender" }));
  expect(screen.queryByText("Không ghim")).toBeNull();
  expect(where()).toBe("/downloads?filter=f1");
});

test("the pages come from the table, filtered by what the engine can do and by the mode", async () => {
  const pages: PageEntry[] = [
    { id: "schedule", path: "/schedule", title: "app.title", advanced: false },
    { id: "devices", path: "/devices", title: "app.title", advanced: false, capability: "fleet" },
    { id: "nope", path: "/nope", title: "app.title", advanced: false, capability: "missing" },
    { id: "jobs", path: "/jobs", title: "app.title", advanced: true },
  ];
  open("/downloads", pages);
  await known();
  const more = screen.getByRole("region", { name: "Khác" });
  expect(within(more).getAllByRole("button")).toHaveLength(2);
  await userEvent.click(screen.getByRole("button", { name: "Đầy đủ" }));
  await waitFor(() => expect(within(screen.getByRole("region", { name: "Khác" })).getAllByRole("button")).toHaveLength(3));
  await userEvent.click(within(screen.getByRole("region", { name: "Khác" })).getAllByRole("button")[0]!);
  expect(where()).toBe("/schedule");
});

test("Đầy đủ is saved in the preferences and shown as chosen", async () => {
  open();
  await known();
  await userEvent.click(screen.getByRole("button", { name: "Đầy đủ" }));
  expect(seen.find((s) => s.method === "PATCH" && s.path === "/api/v1/me/preferences")?.body).toEqual({ mode: "full" });
  await waitFor(() => expect(screen.getByRole("button", { name: "Đầy đủ" })).toHaveAttribute("aria-pressed", "true"));
});

test("the view gets the mode of the preferences at once when the switch is pressed", async () => {
  open();
  await known();
  expect(screen.getByTestId("mode")).toHaveTextContent("simple");
  await userEvent.click(screen.getByRole("button", { name: "Đầy đủ" }));
  await waitFor(() => expect(screen.getByTestId("mode")).toHaveTextContent("full"));
});

test("the speed limit is changed with one patch to the core settings", async () => {
  open();
  await known();
  await userEvent.click(screen.getByRole("button", { name: /Tốc độ/ }));
  await userEvent.click(await screen.findByRole("button", { name: "5,0 MB/s" }));
  const patch = seen.find((s) => s.method === "PATCH" && s.path === "/api/v1/modules/core/settings");
  expect(patch?.body).toEqual({ bytes_per_sec: 5_000_000 });
});

test("the speed shows in bits when the user chose Mbit/s", async () => {
  routes["GET /api/v1/me/preferences"] = () => replyJson({ ...prefs, speed_unit: "Mbit/s" });
  open();
  expect(await screen.findByRole("button", { name: /Tốc độ: 20,0 Mbit\/s/ })).toBeInTheDocument();
});

test("without preferences the frame is simple and the speed is in MB/s", async () => {
  delete routes["GET /api/v1/me/preferences"];
  open();
  await known();
  expect(screen.getByRole("button", { name: /Tốc độ: 2,5 MB\/s/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Đơn giản" })).toHaveAttribute("aria-pressed", "true");
});

test("the speed meter waits for the settings of the core before it can be opened", async () => {
  delete routes["GET /api/v1/modules/core/settings"];
  open();
  await known();
  expect(screen.getByRole("button", { name: /Tốc độ: 2,5 MB\/s/ })).toBeDisabled();
});

test("the menu button opens the side list on a narrow screen and Escape closes it", async () => {
  const { container } = open();
  await known();
  const burger = screen.getByRole("button", { name: "Mở menu" });
  expect(burger).toHaveAttribute("aria-expanded", "false");
  await userEvent.click(burger);
  expect(container.querySelector(".frame")).toHaveAttribute("data-menu", "true");
  expect(burger).toHaveAttribute("aria-expanded", "true");
  await userEvent.keyboard("a");
  expect(container.querySelector(".frame")).toHaveAttribute("data-menu", "true");
  await userEvent.keyboard("{Escape}");
  expect(container.querySelector(".frame")).toHaveAttribute("data-menu", "false");
  await userEvent.click(screen.getByRole("button", { name: "Mở menu" }));
  await userEvent.click(screen.getByRole("button", { name: "Đang chờ 4" }));
  expect(container.querySelector(".frame")).toHaveAttribute("data-menu", "false");
});

test("the close button inside the side list closes it", async () => {
  const { container } = open();
  await known();
  await userEvent.click(screen.getByRole("button", { name: "Mở menu" }));
  await userEvent.click(within(screen.getByRole("complementary")).getByRole("button", { name: "Đóng menu" }));
  expect(container.querySelector(".frame")).toHaveAttribute("data-menu", "false");
});

test("the quick places of a phone open the list and the add view", async () => {
  open();
  await known();
  const tabs = screen.getByRole("navigation", { name: "Đi nhanh" });
  await userEvent.click(within(tabs).getByRole("button", { name: "Thêm" }));
  expect(where()).toBe("/downloads/add");
  expect(within(tabs).getByRole("button", { name: "Thêm" })).toHaveAttribute("aria-current", "page");
  await userEvent.click(within(tabs).getByRole("button", { name: "Tải" }));
  expect(where()).toBe("/downloads");
  expect(within(tabs).getByRole("button", { name: "Tải" })).toHaveAttribute("aria-current", "page");
});

test("the words follow the language", async () => {
  open("/downloads", [], "en");
  expect(await screen.findByRole("button", { name: "Add link" })).toBeInTheDocument();
  expect(screen.getByText("Engine is running")).toBeInTheDocument();
});

test("a reload of the summary follows an event of the stream", async () => {
  open();
  await known();
  summaryAnswer = () => replyJson({ bytes_per_sec: 0, counts: { ...counts, all: 13 } });
  await waitFor(() => expect(handlers.size).toBe(1));
  await act(async () => {
    await new Promise((r) => setTimeout(r, 1050));
    handlers.forEach((fn) => fn());
  });
  expect(await screen.findByText("13")).toBeInTheDocument();
});
