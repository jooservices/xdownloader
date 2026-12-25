// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ACCENTS } from "../data/index.ts";
import { forgetSettings } from "../data/engine-settings.ts";
import { store } from "../data/store.ts";
import { replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { pages } from "../views/settings/pages.tsx";
import { v49 } from "../views/settings/pages/v49.tsx";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

const PREFERENCES = { language: "vi", accent: ACCENTS[0], text_size: "normal", speed_unit: "MB/s", mode: "simple", columns: [], toolbar: ["add", "pause_all"], sound: false, ask_before_adding: true, notify_when_done: true, ask_before_removing: true };
type Values = Record<string, Record<string, unknown>>;
type Sent = { method: string; path: string; ifMatch: string | null; type: string | null; body: unknown };
const START: Values = {
  core: { connections_per_file: null, bytes_per_sec: null, prefetch: true, tries: 10, longest_pause_seconds: 30, replace_slow: true, slow_file_yields: true, check_joint: true, default_root: "rt_1", on_existing: "ask", keep_server_date: true, partial_suffix: ".dang-tai", http2: true, http3: false, browser_like: true },
  library: { checksum: true, scan: "off", signature: true, extract: false },
  torrent: { open_port: true },
};
let values: Values;
let queue: { id: string; files_at_once: number; revision: number };
let sent: Sent[];
let refuse: Response | null;
let readable: boolean;
let theme: string;
let reads: string[];

beforeEach(() => {
  forgetSettings();
  values = structuredClone(START);
  queue = { id: "main", files_at_once: 3, revision: 4 };
  sent = [];
  refuse = null;
  readable = true;
  theme = "light";
  reads = [];
  startEngine().listing(() => replyJson({ items: [], next: null, total: 0 }));
  store.setConnection("open");
  const engine = globalThis.fetch;
  vi.stubGlobal("fetch", (request: Request) => (isOurs(new URL(request.url).pathname) ? answer(request) : engine(request)));
});

afterEach(cleanup);

const MODULE = /^\/modules\/(\w+)\/settings$/;
const isOurs = (url: string): boolean => ["/queues", "/queues/main", "/storage/roots", "/me/preferences"].includes(url.replace("/api/v1", "")) || MODULE.test(url.replace("/api/v1", ""));

async function answer(request: Request): Promise<Response> {
  const path = new URL(request.url).pathname.replace("/api/v1", "");
  const module = MODULE.exec(path)?.[1];
  const text = await request.text();
  const body: Record<string, unknown> | undefined = text === "" ? undefined : JSON.parse(text);
  if (request.method === "GET") {
    return answerRead(path, module);
  }
  sent.push({ method: request.method, path, ifMatch: request.headers.get("If-Match"), type: request.headers.get("Content-Type"), body });
  return refuse ?? answerWrite(module, body ?? {}, request.headers.get("If-Match") ?? "");
}

function answerRead(path: string, module: string | undefined): Response {
  reads.push(path);
  if (!readable) {
    return replyProblem(500);
  }
  if (path === "/me/preferences") {
    return replyJson({ ...PREFERENCES, theme });
  }
  if (path === "/queues") {
    return replyJson([{ ...queue, name: "main", per_site: null, bytes_per_sec: null, paused: false, waiting: 0 }]);
  }
  if (path === "/storage/roots") {
    return replyJson([{ id: "rt_1", path: "/volume1/Tai ve", free_bytes: 1, total_bytes: 2, writable: true, default: true }, { id: "rt_2", path: "/volume2/Phim", free_bytes: 1, total_bytes: 2, writable: true, default: false }]);
  }
  const reply = replyJson({ schema: {}, value: values[module as string] });
  reply.headers.set("ETag", `"${module}-1"`);
  return reply;
}

function answerWrite(module: string | undefined, body: Record<string, unknown>, ifMatch: string): Response {
  if (module === undefined) {
    if (!/^".*"$/.test(ifMatch)) {
      return replyProblem(428, "revision.missing");
    }
    queue = { ...queue, ...body, revision: queue.revision + 1 } as typeof queue;
    return replyJson(queue);
  }
  values[module] = { ...values[module], ...body };
  return replyJson({ value: values[module] });
}

function open() {
  const router = createMemoryRouter(routes, { initialEntries: ["/settings/downloads"] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

/** The labels of the 21 controls, in reading order. */
const NAMES = ["File cùng lúc", "Kết nối mỗi file", "Tổng tốc độ", "Tải sẵn khi hộp thoại còn mở", "Số lần thử lại", "Chờ tối đa", "Đổi kết nối chậm", "File chậm nhường chỗ", "Kiểm lại đoạn nối khi tải tiếp", "Thư mục", "Trùng tên", "Giữ ngày giờ của server", "Đuôi file đang tải", "Kiểm checksum nếu trang có công bố", "Quét virus", "Kiểm chữ ký số", "Tự giải nén", "HTTP/2", "HTTP/3", "Kết nối giống trình duyệt", "Mở port cho torrent"];

function expectStartValues(): void {
  expect(count("File cùng lúc")).toHaveValue("3");
  expect(count("Kết nối mỗi file")).toHaveValue("0");
  expect(count("Tổng tốc độ")).toHaveValue("0 MB/s");
  expect(count("Số lần thử lại")).toHaveValue("10");
  expect(count("Chờ tối đa")).toHaveValue("30 s");
  expect(screen.getByLabelText("Thư mục", { selector: "input" })).toHaveValue("/volume1/Tai ve");
  expect(screen.getByLabelText("Trùng tên", { selector: "input" })).toHaveValue("Hỏi");
  expect(screen.getByLabelText("Quét virus", { selector: "input" })).toHaveValue("Không");
  expect(count("Đuôi file đang tải")).toHaveValue(".dang-tai");
  const on = ["Tải sẵn khi hộp thoại còn mở", "Đổi kết nối chậm", "File chậm nhường chỗ", "Kiểm lại đoạn nối khi tải tiếp", "Giữ ngày giờ của server", "Kiểm checksum nếu trang có công bố", "Kiểm chữ ký số", "HTTP/2", "Kết nối giống trình duyệt", "Mở port cho torrent"];
  const off = ["Tự giải nén", "HTTP/3"];
  on.forEach((name) => expect(screen.getByRole("switch", { name })).toBeChecked());
  off.forEach((name) => expect(screen.getByRole("switch", { name })).not.toBeChecked());
}

function expectOrder(): void {
  const titles = screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent);
  expect(titles).toEqual(["Tải và kết nối", "Mặc định", "Khi có lỗi", "Lưu file", "Sau khi tải", "Giao thức"]);
  const names = screen.getAllByText(/./, { selector: ".setting-name" }).map((n) => n.textContent);
  expect(names).toEqual(NAMES);
  const hints = screen.getAllByText(/./, { selector: ".setting-hint" }).map((n) => n.textContent);
  expect(hints).toEqual(["0 là tự tìm mức tốt nhất cho từng server", "0 là không giới hạn", "Tránh ghép hai phiên bản khác nhau của file", "Dùng khi trang từ chối app tải"]);
  expect(screen.getByLabelText("Nhóm cài đặt", { selector: "input" })).toHaveValue("Tải và kết nối");
}

const ready = () => waitFor(() => expect(screen.getByRole("switch", { name: "HTTP/2" })).toBeEnabled());
const patches = () => sent.map((s) => s.body);
const count = (name: string) => screen.getByRole("textbox", { name });

test("V49 replaces the static page and keeps its path, words and rows", () => {
  expect(pages[1]).toBe(v49);
  expect(v49.id).toBe("downloads");
  expect(v49.groups.map((g) => g.rows.length)).toEqual([4, 5, 4, 4, 4]);
  expect(new Set(v49.groups.flatMap((g) => g.rows.map((r) => r.id))).size).toBe(21);
});

test("AC1 the controls show the start values of the design", async () => {
  open();
  await ready();
  expectStartValues();
});

test("AC2 files at once is one PATCH of the queue when the field is left, and is there after a reload", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.clear(count("File cùng lúc"));
  await user.type(count("File cùng lúc"), "5");
  expect(sent).toEqual([]);
  await user.tab();
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({ method: "PATCH", path: "/queues/main", ifMatch: '"4"', type: "application/json", body: { files_at_once: 5 } });
  await waitFor(() => expect(count("File cùng lúc")).toHaveValue("5"));
  cleanup();
  forgetSettings();
  open();
  await waitFor(() => expect(count("File cùng lúc")).toHaveValue("5"));
});

test("each change is one PATCH of one field of one module, with the ETag", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("switch", { name: "HTTP/3" }));
  await user.click(screen.getByRole("switch", { name: "Kiểm checksum nếu trang có công bố" }));
  await user.click(screen.getByRole("switch", { name: "Mở port cho torrent" }));
  await user.click(screen.getByRole("switch", { name: "Kiểm lại đoạn nối khi tải tiếp" }));
  await waitFor(() => expect(sent).toHaveLength(4));
  expect(sent.map((s) => [s.path, s.ifMatch, s.type, s.body])).toEqual([
    ["/modules/core/settings", '"core-1"', "application/merge-patch+json", { http3: true }],
    ["/modules/library/settings", '"library-1"', "application/merge-patch+json", { checksum: false }],
    ["/modules/torrent/settings", '"torrent-1"', "application/merge-patch+json", { open_port: false }],
    ["/modules/core/settings", '"core-1"', "application/merge-patch+json", { check_joint: false }],
  ]);
});

test("0 is sent as null and a speed is sent in bytes", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.clear(count("Tổng tốc độ"));
  await user.type(count("Tổng tốc độ"), "8");
  await user.tab();
  await user.clear(count("Kết nối mỗi file"));
  await user.type(count("Kết nối mỗi file"), "4");
  await user.tab();
  await waitFor(() => expect(patches()).toEqual([{ bytes_per_sec: 8_000_000 }, { connections_per_file: 4 }]));
  await waitFor(() => expect(count("Tổng tốc độ")).toHaveValue("8 MB/s"));
  await user.clear(count("Tổng tốc độ"));
  await user.type(count("Tổng tốc độ"), "0");
  await user.tab();
  await waitFor(() => expect(patches().at(-1)).toEqual({ bytes_per_sec: null }));
});

test("a number that did not change, or was left empty, is not sent", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(count("Số lần thử lại"));
  await user.tab();
  await user.clear(count("Số lần thử lại"));
  await user.tab();
  expect(sent).toEqual([]);
  expect(count("Số lần thử lại")).toHaveValue("10");
});

test("the folder, the name rule and the scan are picked, and the suffix is typed", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByLabelText("Thư mục", { selector: "input" }));
  await user.click(await screen.findByText("/volume2/Phim", { selector: "[role=option] span" }));
  await user.click(screen.getByLabelText("Trùng tên", { selector: "input" }));
  await user.click(await screen.findByText("Thay file cũ", { selector: "[role=option] span" }));
  await user.click(screen.getByLabelText("Quét virus", { selector: "input" }));
  await user.click(await screen.findByText("ClamAV", { selector: "[role=option] span" }));
  await user.clear(count("Đuôi file đang tải"));
  await user.type(count("Đuôi file đang tải"), ".part");
  await user.tab();
  await waitFor(() => expect(patches()).toEqual([{ default_root: "rt_2" }, { on_existing: "replace" }, { scan: "clamav" }, { partial_suffix: ".part" }]));
  await user.click(count("Đuôi file đang tải"));
  await user.tab();
  expect(sent).toHaveLength(4);
});

test("a refusal is shown with its code and what was typed stays", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  refuse = replyProblem(422, "setting.invalid");
  await user.clear(count("Số lần thử lại"));
  await user.type(count("Số lần thử lại"), "99");
  await user.tab();
  expect(await screen.findByRole("alert")).toHaveTextContent("Không lưu được. Mã lỗi: setting.invalid");
  expect(count("Số lần thử lại")).toHaveValue("99");
  refuse = replyProblem(412, "revision.old");
  await user.click(screen.getByRole("switch", { name: "HTTP/3" }));
  await waitFor(() => expect(screen.getAllByRole("alert")[1]).toHaveTextContent("revision.old"));
  refuse = null;
  await user.click(screen.getByRole("switch", { name: "HTTP/3" }));
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(1));
  expect(screen.getByRole("switch", { name: "HTTP/3" })).toBeChecked();
});

test("a failure that is not a problem is shown as an engine that does not answer", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const before = globalThis.fetch;
  vi.stubGlobal("fetch", async (request: Request) => {
    if (request.method === "PATCH") {
      throw new TypeError("down");
    }
    return before(request);
  });
  await user.click(screen.getByRole("switch", { name: "HTTP/3" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("engine.unreachable");
});

test("AC3 when the engine does not answer the controls are locked and typed text stays", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.clear(count("Số lần thử lại"));
  await user.type(count("Số lần thử lại"), "7");
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByRole("switch", { name: "HTTP/2" })).toBeDisabled();
  expect(count("File cùng lúc")).toBeDisabled();
  expect(count("Số lần thử lại")).toHaveValue("7");
});

test("the controls stay locked while the engine does not give the settings", async () => {
  readable = false;
  open();
  await waitFor(() => expect(reads).toEqual(expect.arrayContaining(["/modules/core/settings", "/modules/library/settings", "/modules/torrent/settings", "/queues"])));
  await act(async () => undefined);
  expect(await screen.findByRole("switch", { name: "HTTP/2" })).toBeDisabled();
  expect(count("File cùng lúc")).toBeDisabled();
});

test("a queue or a module that is missing leaves its controls locked", async () => {
  let answered = 0;
  const before = globalThis.fetch;
  vi.stubGlobal("fetch", async (request: Request) => {
    const path = new URL(request.url).pathname;
    const missing = path.endsWith("/queues") || path.endsWith("/settings");
    answered += missing ? 1 : 0;
    return path.endsWith("/queues") ? replyJson([]) : path.endsWith("/settings") ? replyProblem(404) : before(request);
  });
  open();
  await waitFor(() => expect(answered).toBe(4));
  await act(async () => undefined);
  expect(await screen.findByRole("switch", { name: "HTTP/2" })).toBeDisabled();
  expect(count("File cùng lúc")).toBeDisabled();
});

test("AC4 axe reports nothing and the keyboard reaches every control in reading order", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
  const names: string[] = [];
  for (let step = 0; step < 80; step += 1) {
    await user.tab();
    const now = document.activeElement as HTMLElement;
    names.push(now.getAttribute("aria-label") ?? now.textContent ?? "");
  }
  const order = NAMES;
  let from = 0;
  const at = order.map((name) => (from = names.findIndex((s, i) => i >= from && s.includes(name))));
  expect(at.every((i) => i >= 0)).toBe(true);
  expect(at).toEqual([...at].sort((x, y) => x - y));
});

test("AC1 the groups, the rows, the hints and the page choice for a phone are in the order of the picture", async () => {
  open();
  await ready();
  expectOrder();
});

test("AC1 dark: the same groups, rows, hints and states, and axe reports nothing", async () => {
  theme = "dark";
  open();
  await ready();
  await waitFor(() => expect(document.documentElement.dataset.mantineColorScheme).toBe("dark"));
  expectOrder();
  expectStartValues();
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});

test("AC3 a save that the engine refuses with an error of its own keeps what was typed and shows the code", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  refuse = new Response("down", { status: 500, headers: { "content-type": "text/plain" } });
  await user.clear(count("Đuôi file đang tải"));
  await user.type(count("Đuôi file đang tải"), ".part");
  await user.tab();
  expect(await screen.findByRole("alert")).toHaveTextContent("engine.unreachable");
  expect(count("Đuôi file đang tải")).toHaveValue(".part");
  refuse = null;
  await user.click(count("Đuôi file đang tải"));
  await user.tab();
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  expect(patches()).toEqual([{ partial_suffix: ".part" }, { partial_suffix: ".part" }]);
});

test("AC3 a number that is refused stays as typed", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  refuse = new Response("down", { status: 500, headers: { "content-type": "text/plain" } });
  await user.clear(count("Số lần thử lại"));
  await user.type(count("Số lần thử lại"), "12");
  await user.tab();
  expect(await screen.findByRole("alert")).toHaveTextContent("engine.unreachable");
  expect(count("Số lần thử lại")).toHaveValue("12");
});

test("a queue change with an unquoted If-Match is refused by the engine with 428", async () => {
  const response = answerWrite(undefined, { files_at_once: 5 }, "4");
  expect(response.status).toBe(428);
  expect(await response.json()).toMatchObject({ code: "revision.missing" });
});
