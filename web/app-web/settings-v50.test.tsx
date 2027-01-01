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
import { v50 } from "../views/settings/pages/v50.tsx";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

const POLICY_START = {
  enabled: true,
  types: ["zip", "rar", "7z", "exe", "msi", "iso", "mp4", "mkv", "mp3", "pdf"],
  min_bytes: 512_000,
  skip_sites: ["bank.vn", "mail.google.com"],
  hidden_button_sites: [],
  bypass_key: "alt",
  private_windows: false,
  take_inline: true,
  clipboard: false,
  update_rules: true,
  site_rules: [],
  revision: 7,
};
const MISSES = [{
  at: "2026-12-31T00:02:00.000Z",
  link: "https://files.test/check.zip",
  page: "https://files.test/",
  name: "tai-lieu.zip",
  site: "files.test",
  reason: "type",
}];
type Sent = { method: string; path: string; ifMatch: string | null; type: string | null; body: unknown };
let policy: typeof POLICY_START;
let revision: number;
let sent: Sent[];
let refuse: Response | null;
let theme: string;

beforeEach(() => {
  forgetSettings();
  policy = structuredClone(POLICY_START);
  revision = 7;
  sent = [];
  refuse = null;
  theme = "light";
  startEngine().listing(() => replyJson({ items: [], next: null, total: 0 }));
  store.setConnection("open");
  const engine = globalThis.fetch;
  vi.stubGlobal("fetch", (request: Request) => (isOurs(new URL(request.url).pathname) ? answer(request) : engine(request)));
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const isOurs = (url: string): boolean => ["/me/preferences", "/capture-policy", "/captures/missed"].includes(url.replace("/api/v1", ""));

async function answer(request: Request): Promise<Response> {
  const path = new URL(request.url).pathname.replace("/api/v1", "");
  if (request.method === "GET") {
    if (path === "/me/preferences") return replyJson({ language: "vi", accent: ACCENTS[0], text_size: "normal", speed_unit: "MB/s", mode: "simple", columns: [], toolbar: ["add", "pause_all"], sound: false, ask_before_adding: true, notify_when_done: true, ask_before_removing: true, theme });
    if (path === "/capture-policy") {
      const response = replyJson(policy);
      response.headers.set("ETag", `"${String(revision)}"`);
      return response;
    }
    if (path === "/captures/missed") return replyJson(MISSES);
  }
  const text = await request.text();
  const body: Record<string, unknown> | undefined = text === "" ? undefined : JSON.parse(text);
  sent.push({ method: request.method, path, ifMatch: request.headers.get("If-Match"), type: request.headers.get("Content-Type"), body });
  if (refuse !== null) return refuse;
  policy = { ...policy, ...body, revision: revision + 1 } as typeof POLICY_START;
  revision += 1;
  return replyJson(policy);
}

function open() {
  const router = createMemoryRouter(routes, { initialEntries: ["/settings/capture"] });
  render(<Providers><RouterProvider router={router} /></Providers>);
  return router;
}

const names = [
  "Bắt download của trình duyệt",
  "Loại file",
  "Bỏ qua file nhỏ hơn",
  "PDF và nhạc mở trong trình duyệt",
  "Cửa sổ ẩn danh",
  "Danh sách",
  "Phím bỏ qua một lần",
  "Quy tắc trang web tự cập nhật",
  "Theo dõi clipboard",
  "Vì sao một link không được bắt",
] as const;
const ready = () => waitFor(() => expect(screen.getByRole("switch", { name: names[0] })).toBeEnabled());
const patches = () => sent.map((item) => item.body);

test("V50 replaces the capture placeholder at the same position and keeps the design groups", () => {
  expect(pages[2]).toBe(v50);
  expect(v50.id).toBe("capture");
  expect(v50.groups.map((group) => group.rows.length)).toEqual([5, 2, 3]);
  expect(new Set(v50.groups.flatMap((group) => group.rows.map((row) => row.id))).size).toBe(10);
});

test("AC1 the V50 controls show the design sample in light and dark", async () => {
  open();
  await ready();
  expect(screen.getAllByRole("heading", { level: 2 }).map((heading) => heading.textContent)).toEqual(["Bắt link", "Bắt gì", "Trang không bắt", "Khác"]);
  expect(screen.getByRole("textbox", { name: "Loại file" })).toHaveValue("zip, rar, 7z, exe, msi, iso, mp4, mkv, mp3, pdf");
  expect(screen.getByRole("textbox", { name: "Bỏ qua file nhỏ hơn" })).toHaveValue("512 KB");
  expect(screen.getByRole("textbox", { name: "Danh sách" })).toHaveValue("bank.vn\nmail.google.com");
  expect(screen.getByLabelText("Phím bỏ qua một lần", { selector: "input" })).toHaveValue("Alt");
  expect(screen.getByRole("switch", { name: names[0] })).toBeChecked();
  expect(screen.getByRole("switch", { name: names[3] })).toBeChecked();
  expect(screen.getByRole("switch", { name: names[4] })).not.toBeChecked();
  expect(screen.getByRole("switch", { name: names[7] })).toBeChecked();
  expect(screen.getByRole("switch", { name: names[8] })).not.toBeChecked();
  theme = "dark";
  cleanup();
  open();
  await ready();
  await waitFor(() => expect(document.documentElement.dataset.mantineColorScheme).toBe("dark"));
  expect(screen.getByRole("switch", { name: names[8] })).not.toBeChecked();
});

test("each V50 edit PATCHes one capture-policy field with the current ETag", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("switch", { name: names[0] }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({ method: "PATCH", path: "/capture-policy", ifMatch: '"7"', type: "application/json", body: { enabled: false } });
  await user.click(screen.getByRole("switch", { name: names[8] }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]).toMatchObject({ path: "/capture-policy", ifMatch: '"8"', body: { clipboard: true } });
  await user.click(screen.getByRole("switch", { name: names[3] }));
  await waitFor(() => expect(sent).toHaveLength(3));
  expect(sent[2]).toMatchObject({ ifMatch: '"9"', body: { take_inline: false } });
  await user.click(screen.getByRole("switch", { name: names[4] }));
  await waitFor(() => expect(sent).toHaveLength(4));
  expect(sent[3]).toMatchObject({ ifMatch: '"10"', body: { private_windows: true } });
  await user.click(screen.getByRole("switch", { name: names[7] }));
  await waitFor(() => expect(sent).toHaveLength(5));
  expect(sent[4]).toMatchObject({ ifMatch: '"11"', body: { update_rules: false } });
});

test("types and site exclusions save as arrays, and V69's missed-link list explains a removed ZIP type", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const types = screen.getByRole("textbox", { name: "Loại file" });
  await user.clear(types);
  await user.type(types, "rar, 7z, exe");
  await user.tab();
  await waitFor(() => expect(patches()).toEqual([{ types: ["rar", "7z", "exe"] }]));
  expect(sent[0]).toMatchObject({ ifMatch: '"7"', body: { types: ["rar", "7z", "exe"] } });
  const sites = screen.getByRole("textbox", { name: "Danh sách" });
  await user.clear(sites);
  await user.type(sites, "bank.vn\nnew.example");
  await user.tab();
  await waitFor(() => expect(patches()).toEqual([{ types: ["rar", "7z", "exe"] }, { skip_sites: ["bank.vn", "new.example"] }]));
  await user.click(screen.getByRole("button", { name: "Xem" }));
  expect(await screen.findByRole("heading", { name: "Không bắt trong 10 phút qua" })).toBeTruthy();
  expect(screen.getByText("Loại file này không bắt")).toBeTruthy();
  expect(screen.getByText("tai-lieu.zip")).toBeTruthy();
});

test("min_bytes uses decimal KB and the bypass key sends its API value", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const minimum = screen.getByRole("textbox", { name: "Bỏ qua file nhỏ hơn" });
  await user.clear(minimum);
  await user.type(minimum, "640");
  await user.tab();
  await waitFor(() => expect(patches()).toEqual([{ min_bytes: 640_000 }]));
  expect(sent[0]?.ifMatch).toBe('"7"');
  await user.click(screen.getByRole("combobox", { name: "Phím bỏ qua một lần" }));
  await user.keyboard("{ArrowDown}{Enter}");
  await waitFor(() => expect(patches()).toEqual([{ min_bytes: 640_000 }, { bypass_key: "ctrl" }]));
  expect(sent[1]?.ifMatch).toBe('"8"');
});

test("revision and invalid-setting refusals use their catalogue sentences and keep typed text", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const sites = screen.getByRole("textbox", { name: "Danh sách" });
  refuse = new Response(JSON.stringify({ type: "x", status: 422, code: "setting.invalid", values: { field: "skip_sites" }, request_id: "r" }), { status: 422, headers: { "content-type": "application/problem+json" } });
  await user.clear(sites);
  await user.type(sites, "new.example");
  await user.tab();
  expect(await screen.findByRole("alert")).toHaveTextContent("Giá trị của skip_sites chưa đúng. Sửa trong thiết lập.");
  expect(sites).toHaveValue("new.example");
  refuse = replyProblem(412, "revision.old");
  await user.click(screen.getByRole("switch", { name: names[0] }));
  expect(await screen.findByText("Có người đã sửa dữ liệu này trước bạn. Tải lại rồi sửa lại.")).toBeTruthy();
});

test("AC3 a lost engine shows the frame message, disables actions, and keeps typed text", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const types = screen.getByRole("textbox", { name: "Loại file" });
  await user.clear(types);
  await user.type(types, "zip, rar");
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByRole("switch", { name: names[0] })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Xem" })).toBeDisabled();
  expect(types).toBeDisabled();
  expect(types).toHaveValue("zip, rar");
});

test("AC4 keyboard order reaches each control and axe runs WCAG 2.2 AA with zero violations", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const audit = await axe.run(document.body, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] } });
  expect(audit.violations.map((violation) => violation.id)).toEqual([]);
  const seen: string[] = [];
  for (let step = 0; step < 80; step += 1) {
    await user.tab();
    const current = document.activeElement as HTMLElement;
    seen.push(current.getAttribute("aria-label") ?? current.textContent ?? "");
  }
  let from = 0;
  const positions = names.map((name) => (from = seen.findIndex((label, index) => index >= from && label.includes(name))));
  expect(positions.every((position) => position >= 0)).toBe(true);
  expect(positions).toEqual([...positions].sort((left, right) => left - right));
  const view = screen.getByRole("button", { name: "Xem" });
  for (let step = 0; step < 40 && document.activeElement !== view; step += 1) await user.tab();
  expect(document.activeElement).toBe(view);
  await user.keyboard("{Enter}");
  expect(await screen.findByRole("heading", { name: "Không bắt trong 10 phút qua" })).toBeTruthy();
});
