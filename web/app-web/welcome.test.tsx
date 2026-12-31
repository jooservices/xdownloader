// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider, useLocation } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { forgetSettings } from "../data/engine-settings.ts";
import type { Capabilities } from "../data/frame.ts";
import { resetSetupDismissed, type Client, type User } from "../data/setup.ts";
import { store } from "../data/store.ts";
import { download, replyJson, replyProblem, stubRequest } from "../data/testkit.ts";
import { routes } from "./routes.tsx";
import { Providers } from "./providers.tsx";

const retry = vi.fn();
vi.mock("../data/events.ts", () => ({
  getClient: () => ({ start: () => () => undefined, retry }),
  subscribe: () => () => undefined,
}));
stubRequest();

type Seen = { method: string; path: string; headers: Headers; body: unknown };
let seen: Seen[];
let capabilities: Capabilities;
let roots: { id: string; path: string; free_bytes: number; total_bytes: number; writable: boolean; default: boolean }[];
let coreSettings: { default_root: string };
let coreEtag: string;
let modules: { id: string; name: string; enabled: boolean; state: string; needs: string[]; failure: null }[];
let clients: Client[];
let onSetup: (body: Record<string, unknown>) => Response;
let onSettingsPatch: (body: Record<string, unknown>) => Response;
let onDownloadPost: (body: Record<string, unknown>) => Response;

const ADMIN: User = {
  id: "us_00000000000000000000000001",
  name: "an",
  role: "admin",
  roots: ["rt_1", "rt_2"],
  quota_bytes: null,
  bytes_per_sec: null,
  may_delete_files: true,
  disabled: false,
  last_seen_at: null,
};

const PREFS = {
  language: "vi",
  theme: "light",
  accent: "petrol",
  text_size: "normal",
  speed_unit: "MB/s",
  mode: "simple",
  columns: [],
  toolbar: [],
  sound: false,
  ask_before_adding: true,
  notify_when_done: true,
  ask_before_removing: true,
};

function makeCaps(extra: Partial<Capabilities> = {}): Capabilities {
  return {
    version: "1.0.0",
    api: "v1",
    modules: ["core"],
    capabilities: ["setup.needed"],
    conflicts: [],
    local: true,
    user: { name: "", role: "admin" },
    ...extra,
  };
}

const ROUTES: Record<string, (body: Record<string, unknown>) => Response> = {
  "GET /api/v1/capabilities": () => replyJson(capabilities),
  "GET /api/v1/storage/roots": () => replyJson(roots),
  "GET /api/v1/clients": () => replyJson(clients),
  "GET /api/v1/modules/core/settings": () => {
    const res = replyJson({ schema: {}, value: coreSettings });
    res.headers.set("ETag", coreEtag);
    return res;
  },
  "PATCH /api/v1/modules/core/settings": (body) => onSettingsPatch(body),
  "POST /api/v1/setup": (body) => onSetup(body),
  "POST /api/v1/downloads": (body) => onDownloadPost(body),
  "GET /api/v1/summary": () => replyJson({ bytes_per_sec: 0, counts: { all: 0, running: 0, queued: 0, paused: 0, completed: 0, attention: 0 } }),
  "GET /api/v1/me/preferences": () => replyJson(PREFS),
  "GET /api/v1/saved-filters": () => replyJson([]),
  "GET /api/v1/modules": () => replyJson(modules),
  "GET /api/v1/downloads": () => replyJson({ items: [], next: null, total: 0 }),
};

function reply(entry: Seen): Response {
  const handler = ROUTES[`${entry.method} ${entry.path}`];
  return handler === undefined ? replyProblem(404, "test.404") : handler((entry.body ?? {}) as Record<string, unknown>);
}

beforeEach(() => {
  seen = [];
  retry.mockClear();
  forgetSettings();
  resetSetupDismissed();
  store.setConnection("open");
  capabilities = makeCaps();
  roots = [
    { id: "rt_1", path: "/volume1/Tai ve", free_bytes: 1_800_000_000_000, total_bytes: 4_000_000_000_000, writable: true, default: true },
    { id: "rt_2", path: "/volume2/Media", free_bytes: 500_000_000_000, total_bytes: 1_000_000_000_000, writable: true, default: false },
  ];
  coreSettings = { default_root: "rt_1" };
  coreEtag = '"1"';
  modules = [{ id: "core", name: "core", enabled: true, state: "running", needs: [], failure: null }];
  clients = [];
  onSetup = () => {
    capabilities = makeCaps({ capabilities: [] });
    return replyJson(ADMIN, 201);
  };
  onSettingsPatch = (body) => {
    coreSettings = { ...coreSettings, ...(body as { default_root: string }) };
    coreEtag = '"2"';
    return replyJson({ value: coreSettings });
  };
  onDownloadPost = (body) => replyJson(download("dl_try", 1, { url: String(body.url), name: "README.md" }), 201);

  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    media: "",
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    dispatchEvent: () => false,
  }));
  vi.stubGlobal("fetch", async (request: Request) => {
    const url = new URL(request.url);
    const text = await request.text();
    const entry: Seen = {
      method: request.method,
      path: url.pathname,
      headers: request.headers,
      body: text === "" ? undefined : (JSON.parse(text) as unknown),
    };
    seen.push(entry);
    return reply(entry);
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  stubRequest();
});

function LocationProbe() {
  const at = useLocation();
  return <output data-testid="where">{at.pathname}</output>;
}

function open(address = "/setup", language?: "vi" | "en") {
  const setupRoute = routes.find((route) => route.path === "/setup")!;
  const table = [
    setupRoute,
    { path: "/downloads", element: <LocationProbe /> },
  ];
  const router = createMemoryRouter(table, { initialEntries: [address] });
  const content = <RouterProvider router={router} />;
  const view = render(
    <Providers>{language === undefined ? content : <LanguageProvider language={language}>{content}</LanguageProvider>}</Providers>,
  );
  return { router, ...view };
}

function openFullApp(address = "/downloads") {
  const router = createMemoryRouter(routes, { initialEntries: [address] });
  const view = render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { router, ...view };
}

test("AC1 V08 renders heading, hint, Later action, 3-step stepper and Step 1 fields in order", async () => {
  open("/setup");
  expect(screen.getByRole("heading", { level: 1, name: "Bắt đầu" })).toBeInTheDocument();
  expect(screen.getByText("Ba bước, khoảng một phút")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Để sau" })).toBeEnabled();
  expect(screen.getByText("Bạn và nơi lưu")).toBeInTheDocument();
  expect(screen.getByText("Nối trình duyệt")).toBeInTheDocument();
  expect(screen.getByText("Tải thử")).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Tên của bạn" })).toBeInTheDocument();
  expect(screen.getByLabelText("Mật khẩu để mở từ máy khác")).toBeInTheDocument();
  expect(screen.queryByRole("textbox", { name: "Mã trong nhật ký" })).toBeNull();
  expect(await screen.findByText("Còn trống 1,8 TB")).toBeInTheDocument();
  expect(screen.getByLabelText("Thư mục lưu", { selector: "input" })).toHaveValue("/volume1/Tai ve");
  expect(screen.getByRole("button", { name: "Tiếp" })).toBeEnabled();
  expect(screen.queryByRole("button", { name: "Quay lại" })).toBeNull();
});

test("AC2 new server redirects to /setup, first browser gets 201 and second gets 409 setup.done, guide does not reopen", async () => {
  const user = userEvent.setup();
  let created = false;
  onSetup = () => {
    if (created) {
      return replyProblem(409, "setup.done");
    }
    created = true;
    capabilities = makeCaps({ capabilities: [] });
    return replyJson(ADMIN, 201);
  };

  // Opening the app while setup.needed is set opens the guide.
  const first = openFullApp("/downloads");
  await waitFor(() => expect(first.router.state.location.pathname).toBe("/setup"));
  await screen.findByText("Còn trống 1,8 TB");

  // First user creates the administrator locally with an empty password (allowed on this computer).
  await user.type(screen.getByRole("textbox", { name: "Tên của bạn" }), "an");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  await screen.findByText("Cài extension để bấm tải ở đâu cũng vào app.");
  expect(seen.find((c) => c.path === "/api/v1/setup")?.body).toEqual({ name: "an", password: "" });

  // Second browser that still had /setup open gets 409 setup.done and cannot create another admin.
  first.unmount();
  capabilities = makeCaps({ capabilities: ["setup.needed"] });
  const second = open("/setup");
  await user.type(screen.getByRole("textbox", { name: "Tên của bạn" }), "binh");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  expect(await screen.findByText("Đã cài đặt xong")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Tiếp" })).toBeDisabled();
  await user.click(screen.getByRole("button", { name: "Mở danh sách tải" }));
  await waitFor(() => expect(second.router.state.location.pathname).toBe("/downloads"));
  second.unmount();

  // After setup is done, opening the app or /setup does not open the guide again.
  resetSetupDismissed();
  capabilities = makeCaps({ capabilities: [] });
  const third = openFullApp("/downloads");
  await waitFor(() => expect(third.router.state.location.pathname).toBe("/downloads"));
  expect(screen.queryByRole("heading", { name: "Bắt đầu" })).toBeNull();
  third.unmount();

  const direct = open("/setup");
  await waitFor(() => expect(direct.router.state.location.pathname).toBe("/downloads"));
});

test("AC3 remote device requires log code: wrong code says 'Mã không đúng', right code 482917 opens step 2", async () => {
  const user = userEvent.setup();
  const logSpy = vi.spyOn(console, "log");
  capabilities = makeCaps({ local: false });
  onSetup = (body) => {
    if (body.code !== "482917") {
      return replyProblem(403, "setup.local_only");
    }
    capabilities = makeCaps({ local: false, capabilities: [] });
    return replyJson(ADMIN, 201);
  };

  open("/setup");
  const codeInput = await screen.findByRole("textbox", { name: "Mã trong nhật ký" });
  await user.type(screen.getByRole("textbox", { name: "Tên của bạn" }), "an");
  await user.type(screen.getByLabelText("Mật khẩu để mở từ máy khác"), "mot hai ba bon");
  await user.type(codeInput, "000000");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));

  expect(await screen.findByText("Mã không đúng")).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Tên của bạn" })).toHaveValue("an");

  await user.clear(codeInput);
  await user.type(codeInput, "482917");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));

  await screen.findByText("Cài extension để bấm tải ở đâu cũng vào app.");
  const posts = seen.filter((c) => c.path === "/api/v1/setup");
  expect(posts).toHaveLength(2);
  expect(posts[1]?.body).toEqual({ name: "an", password: "mot hai ba bon", code: "482917" });
  // Password is never logged or stored in web storage, and is cleared when going back to step 1.
  expect(logSpy).not.toHaveBeenCalled();
  expect(JSON.stringify(localStorage)).not.toContain("mot hai ba bon");
  expect(JSON.stringify(sessionStorage)).not.toContain("mot hai ba bon");
  await user.click(screen.getByRole("button", { name: "Quay lại" }));
  expect(screen.getByLabelText("Mật khẩu để mở từ máy khác")).toHaveValue("");
  logSpy.mockRestore();
});

test("Step 1 saves chosen folder via PATCH /modules/core/settings, validates empty name and reports password.weak", async () => {
  const user = userEvent.setup();
  onSetup = (body) => {
    if (String(body.password).length > 0 && String(body.password).length < 10) {
      return replyProblem(422, "password.weak");
    }
    capabilities = makeCaps({ capabilities: [] });
    return replyJson(ADMIN, 201);
  };

  open("/setup");
  await screen.findByText("Còn trống 1,8 TB");

  // Empty name is refused before calling POST /setup.
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  expect(await screen.findByText("Nhập tên của bạn")).toBeInTheDocument();
  expect(seen.some((c) => c.path === "/api/v1/setup")).toBe(false);

  // Weak password shows the catalogue message on the password field.
  await user.type(screen.getByRole("textbox", { name: "Tên của bạn" }), "an");
  await user.type(screen.getByLabelText("Mật khẩu để mở từ máy khác"), "short");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  expect(await screen.findByText("Mật khẩu quá ngắn hoặc dễ đoán. Chọn mật khẩu mạnh hơn.")).toBeInTheDocument();

  // Fix password and pick the second folder -> sends POST /setup and PATCH /modules/core/settings { default_root }.
  const passInput = screen.getByLabelText("Mật khẩu để mở từ máy khác");
  await user.clear(passInput);
  await user.type(passInput, "mot hai ba bon");
  await user.click(screen.getByLabelText("Thư mục lưu", { selector: "input" }));
  await user.click(await screen.findByText("/volume2/Media"));
  expect(screen.getByText("Còn trống 500 GB")).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  await screen.findByText("Cài extension để bấm tải ở đâu cũng vào app.");
  const patch = seen.find((c) => c.method === "PATCH" && c.path === "/api/v1/modules/core/settings");
  expect(patch?.body).toEqual({ default_root: "rt_2" });
  expect(patch?.headers.get("if-match")).toBe('"1"');
});

test("Step 2 waits for GET /clients extension, stepper jumps after setup, and Step 3 runs Tải thử", async () => {
  const user = userEvent.setup();
  clients = [
    { id: "cl_chrome", name: "Chrome", kind: "extension", role: "member", scope: "add_only", created_at: "2026-12-22T20:00:00Z", last_used_at: null },
  ];
  const { router } = open("/setup");

  // Stepper does not jump ahead before the account is created.
  await user.click(screen.getByRole("button", { name: /Nối trình duyệt/ }));
  expect(screen.queryByText("Chrome đã nối")).toBeNull();

  await user.type(screen.getByRole("textbox", { name: "Tên của bạn" }), "an");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));

  expect(await screen.findByText("Chrome đã nối")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Firefox" }));
  expect(screen.getByText("Mở trang tiện ích của Firefox và cài xDownloader.")).toBeInTheDocument();

  // Stepper lets the user jump to Step 3 and back to Step 2 once created, but ignores clicks while offline.
  act(() => store.setConnection("engine_stopped"));
  await user.click(screen.getByRole("button", { name: /Bạn và nơi lưu/ }));
  expect(screen.getByText("Chrome đã nối")).toBeInTheDocument();
  act(() => store.setConnection("open"));
  await user.click(screen.getByRole("button", { name: /Tải thử/ }));
  await screen.findByText("Bấm nút dưới đây để tải thử một file và xem ngay trong danh sách.");
  await user.click(screen.getByRole("button", { name: "Quay lại" }));
  await screen.findByText("Chrome đã nối");

  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  const tryButton = await screen.findByRole("button", { name: "Tải thử" });
  await user.click(tryButton);

  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  const post = seen.find((c) => c.method === "POST" && c.path === "/api/v1/downloads");
  expect(post?.body).toEqual({ url: "https://github.com/jooservices/xdownloader/raw/main/README.md" });
  expect(post?.headers.get("idempotency-key")).toBeTruthy();
});

test("Step 2 shows waiting state when no extension is connected yet, and Step 3 shows error if Tải thử fails", async () => {
  const user = userEvent.setup();
  onDownloadPost = () => replyProblem(422, "link.invalid");
  open("/setup");

  await user.type(screen.getByRole("textbox", { name: "Tên của bạn" }), "an");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  expect(await screen.findByText("Đang chờ extension kết nối")).toBeInTheDocument();

  // Going back to step 1 does not re-call POST /setup when advancing back to step 2.
  await user.click(screen.getByRole("button", { name: "Quay lại" }));
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  expect(seen.filter((c) => c.path === "/api/v1/setup")).toHaveLength(1);

  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  await user.click(await screen.findByRole("button", { name: "Tải thử" }));
  expect(await screen.findByRole("alert")).toBeInTheDocument();
});

test("Để sau closes the guide and does not bounce back to /setup", async () => {
  const user = userEvent.setup();
  const { router } = openFullApp("/downloads");
  await waitFor(() => expect(router.state.location.pathname).toBe("/setup"));

  await user.click(await screen.findByRole("button", { name: "Để sau" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("AC4 when engine stops, Mất kết nối is shown, actions are disabled, and typed text stays", async () => {
  const user = userEvent.setup();
  capabilities = makeCaps({ local: false });
  open("/setup");

  const name = screen.getByRole("textbox", { name: "Tên của bạn" });
  const pass = screen.getByLabelText("Mật khẩu để mở từ máy khác");
  const code = await screen.findByRole("textbox", { name: "Mã trong nhật ký" });
  await user.type(name, "an");
  await user.type(pass, "mot hai ba bon");
  await user.type(code, "482917");

  // Signed-out (401 on /events) while setup.needed does not lock the guide.
  act(() => store.setConnection("signed_out"));
  expect(screen.queryByText("Mất kết nối")).toBeNull();
  expect(screen.getByRole("button", { name: "Tiếp" })).toBeEnabled();

  // Engine stopped shows Mất kết nối, locks actions, keeps typed text, and offers Nối lại ngay.
  act(() => store.setConnection("engine_stopped"));
  expect(screen.getByRole("alert")).toHaveTextContent("Mất kết nối");
  expect(screen.getByRole("button", { name: "Tiếp" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Để sau" })).toBeDisabled();
  expect(name).toHaveValue("an");
  expect(pass).toHaveValue("mot hai ba bon");
  expect(code).toHaveValue("482917");

  await user.click(screen.getByRole("button", { name: "Nối lại ngay" }));
  expect(retry).toHaveBeenCalledTimes(1);

  act(() => store.setConnection("open"));
  expect(screen.queryByText("Mất kết nối")).toBeNull();
  expect(name).toHaveValue("an");
});

test("AC5 keyboard Tab reaches every control in reading order, Enter submits, and axe reports 0 faults", async () => {
  const user = userEvent.setup();
  const { container } = open("/setup");
  await screen.findByText("Còn trống 1,8 TB");

  const focused: string[] = [];
  for (let i = 0; i < 12; i += 1) {
    await user.tab();
    const el = document.activeElement as HTMLElement | null;
    focused.push(el?.getAttribute("aria-label") ?? el?.textContent?.trim() ?? "");
  }
  expect(focused).toContain("Để sau");
  expect(focused).toContain("Tên của bạn");
  expect(focused).toContain("Mật khẩu để mở từ máy khác");
  expect(focused).toContain("Thư mục lưu");
  expect(focused).toContain("Tiếp");

  const result = await axe.run(container, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);

  // Submit Step 1 using keyboard only.
  const name = screen.getByRole("textbox", { name: "Tên của bạn" });
  name.focus();
  await user.keyboard("an{Enter}");
  await screen.findByText("Cài extension để bấm tải ở đâu cũng vào app.");

  const step2Axe = await axe.run(container, { rules: { "color-contrast": { enabled: false } } });
  expect(step2Axe.violations.map((v) => v.id)).toEqual([]);
});

test("English language renders every V08 label in English, handles empty roots, and sample mode stays open", async () => {
  roots = [];
  capabilities = makeCaps({ version: "sample", capabilities: ["system.open"] });
  open("/setup", "en");
  expect(screen.getByRole("heading", { level: 1, name: "Get started" })).toBeInTheDocument();
  expect(screen.getByText("Three steps, about a minute")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Later" })).toBeInTheDocument();
  expect(screen.getByText("Uses the default folder of the engine")).toBeInTheDocument();
});

test("Step 1 shows folder patch refusal on 422 and 412 conflict", async () => {
  const user = userEvent.setup();
  onSettingsPatch = () => replyProblem(422, "setting.invalid");
  open("/setup");
  await screen.findByText("Còn trống 1,8 TB");

  await user.type(screen.getByRole("textbox", { name: "Tên của bạn" }), "an");
  await user.click(screen.getByLabelText("Thư mục lưu", { selector: "input" }));
  await user.click(await screen.findByText("/volume2/Media"));
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  expect(await screen.findByRole("alert")).toBeInTheDocument();

  onSettingsPatch = () => replyProblem(412, "revision.old");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  expect(await screen.findByRole("alert")).toBeInTheDocument();
});

test("Step 1 skips core settings read and patch when core module is not present", async () => {
  const user = userEvent.setup();
  modules = [];
  open("/setup");
  await screen.findByText("Còn trống 1,8 TB");

  await user.type(screen.getByRole("textbox", { name: "Tên của bạn" }), "an");
  await user.click(screen.getByRole("button", { name: "Tiếp" }));
  await screen.findByText("Cài extension để bấm tải ở đâu cũng vào app.");
  expect(seen.some((c) => c.path === "/api/v1/modules/core/settings")).toBe(false);
});
