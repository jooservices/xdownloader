// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { replyJson, startEngine, stubRequest } from "../data/testkit.ts";
import { Control } from "../views/settings/Control.tsx";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

beforeEach(() => {
  startEngine().listing(() => replyJson({ items: [], next: null, total: 0 }));
  const policy = {
    enabled: true, types: ["zip", "rar"], min_bytes: 512_000, skip_sites: [], hidden_button_sites: [], bypass_key: "alt",
    private_windows: false, take_inline: true, clipboard: false, update_rules: true, site_rules: [], revision: 1,
  };
  const engine = globalThis.fetch;
  vi.stubGlobal("fetch", async (request: Request) => {
    const path = new URL(request.url).pathname;
    if (path === "/api/v1/capture-policy" && request.method === "GET") {
      const response = replyJson(policy);
      response.headers.set("ETag", '"1"');
      return response;
    }
    if (path === "/api/v1/capture-policy" && request.method === "PATCH") {
      Object.assign(policy, await request.json());
      return replyJson(policy);
    }
    return engine(request);
  });
  store.setConnection("open");
});

afterEach(cleanup);

function open(address: string) {
  const router = createMemoryRouter(routes, { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const search = () => screen.getByRole("textbox", { name: "Tìm trong cài đặt" });

test("AC1 the first page is open, with its groups, rows and hints", () => {
  open("/settings");
  expect(screen.getByRole("heading", { level: 1, name: "Cài đặt" })).toBeTruthy();
  expect(screen.getByText("Thay đổi được lưu ngay")).toBeTruthy();
  expect(screen.getByRole("heading", { level: 2, name: "Chung và giao diện" })).toBeTruthy();
  expect(screen.getByRole("heading", { level: 2, name: "Giao diện" })).toBeTruthy();
  expect(screen.getByText("Tắt thì link vào thẳng danh sách")).toBeTruthy();
  const nav = screen.getByRole("navigation", { name: "Nhóm cài đặt" });
  expect(within(nav).getAllByRole("button").map((b) => b.textContent).slice(0, 3)).toEqual(["Chung và giao diện", "Tải và kết nối", "Bắt link"]);
  expect(within(nav).getAllByRole("button").at(-1)?.textContent).toBe("Nhật ký thao tác");
  expect(within(nav).getByRole("button", { name: "Chung và giao diện" })).toHaveAttribute("aria-current", "page");
});

test("AC1 the settings entry of the side list is active on every settings page", () => {
  open("/settings/proxy");
  expect(screen.getAllByRole("heading", { level: 2, name: "Proxy và chứng chỉ" })).toHaveLength(1);
  expect(document.querySelector("[aria-current='page']")).toBeTruthy();
});

test("AC2 a word without accents lists the matching settings with their page", async () => {
  const user = userEvent.setup();
  open("/settings");
  await user.type(search(), "ket noi");
  expect(screen.getByRole("heading", { level: 2, name: "3 kết quả" })).toBeTruthy();
  const results = screen.getAllByRole("button").filter((b) => b.className.includes("hit"));
  expect(results.map((b) => b.textContent)).toEqual([
    "Kết nối mỗi fileTải và kết nối",
    "Đổi kết nối chậmTải và kết nối",
    "Kết nối giống trình duyệtTải và kết nối",
  ]);
  expect(within(screen.getByRole("navigation", { name: "Nhóm cài đặt" })).queryByRole("button", { current: "page" })).toBeNull();
});

test("a page found by its title is shown as a page, and a word that is nowhere says so", async () => {
  const user = userEvent.setup();
  open("/settings");
  await user.type(search(), "chung va");
  expect(screen.getByText("Trang cài đặt")).toBeTruthy();
  await user.clear(search());
  await user.type(search(), "zzzz");
  expect(screen.getByText("Không có cài đặt nào khớp. Thử từ khác.")).toBeTruthy();
});

test("a result opens its page and moves the focus to the row", async () => {
  const user = userEvent.setup();
  const router = open("/settings?q=ket%20noi");
  expect(search()).toHaveValue("ket noi");
  await user.click(screen.getByRole("button", { name: /Đổi kết nối chậm/ }));
  expect(router.state.location.pathname).toBe("/settings/downloads");
  expect(search()).toHaveValue("");
  expect(document.activeElement?.id).toMatch(/^row-downloads-/);
  expect(document.activeElement?.textContent).toContain("Đổi kết nối chậm");
});

test("a page found by its title opens without a row to focus", async () => {
  const user = userEvent.setup();
  const router = open("/settings");
  await user.type(search(), "giao thuc");
  await user.click(screen.getByText("Trang cài đặt").closest("button") as HTMLElement);
  expect(router.state.location.pathname + router.state.location.search).toBe("/settings/downloads");
});

test("the list of pages and the choice for a phone open a page", async () => {
  const user = userEvent.setup();
  const router = open("/settings");
  await user.click(within(screen.getByRole("navigation", { name: "Nhóm cài đặt" })).getByRole("button", { name: "Bắt link" }));
  expect(router.state.location.pathname).toBe("/settings/capture");
  await user.click(screen.getByLabelText("Nhóm cài đặt", { selector: "input" }));
  await user.click(await screen.findByText("Thông báo", { selector: "[role=option] span" }));
  expect(router.state.location.pathname).toBe("/settings/notify");
});

test("AC3 when the engine does not answer actions stop and the typed text stays", async () => {
  const user = userEvent.setup();
  open("/settings");
  await user.type(search(), "ket noi");
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(search()).toHaveValue("ket noi");
  expect(screen.getAllByRole("button").filter((b) => b.className.includes("hit")).every((b) => (b as HTMLButtonElement).disabled)).toBe(true);
  act(() => store.setConnection("open"));
  await user.clear(search());
  act(() => store.setConnection("engine_stopped"));
  await waitFor(() => expect(screen.getByRole("switch", { name: "Báo khi tải xong" })).toBeDisabled());
  expect(within(screen.getByRole("navigation", { name: "Nhóm cài đặt" })).getByRole("button", { name: "Bắt link" })).toBeDisabled();
});

test("switch, number, text and choice controls are drawn and keep what is typed", async () => {
  const user = userEvent.setup();
  open("/settings/capture");
  expect(screen.getByRole("textbox", { name: "Bỏ qua file nhỏ hơn" })).toBeTruthy();
  expect(screen.getByLabelText("Phím bỏ qua một lần", { selector: "input" })).toBeTruthy();
  await user.click(screen.getByRole("switch", { name: "Bắt download của trình duyệt" }));
  await waitFor(() => expect(screen.getByRole("switch", { name: "Bắt download của trình duyệt" })).not.toBeChecked());
  cleanup();
  open("/settings/sites");
  expect(screen.getByRole("textbox", { name: "User-Agent" })).toHaveValue("Mozilla/5.0");
});

test("a choice of two is a segmented control, an area is a text area, an action is a button", () => {
  open("/settings/general");
  expect(screen.getAllByRole("radio").length).toBeGreaterThan(0);
  expect(screen.getByRole("radio", { name: "Đơn giản" })).toBeTruthy();
  cleanup();
  open("/settings/capture");
  expect(screen.getByRole("textbox", { name: "Loại file" }).tagName).toBe("TEXTAREA");
  expect(screen.getByRole("button", { name: "Xem" })).toBeTruthy();
  cleanup();
  open("/settings/about");
  expect(screen.getAllByRole("radio").length).toBeGreaterThan(0);
  cleanup();
  render(<Providers><Control name="settings.capture.t11" spec={{ kind: "text", value: "bank.vn\nmail.google.com", area: true }} /></Providers>);
  expect(screen.getByRole("textbox", { name: "Danh sách" }).tagName).toBe("TEXTAREA");
});

test("a note is a tag and a secret is a password field", () => {
  open("/settings/access");
  expect(screen.getByText("Đang bật")).toBeTruthy();
  cleanup();
  open("/settings/ai");
  expect(screen.getByLabelText("API key", { selector: "input" })).toHaveAttribute("type", "password");
});

test("AC4 with a keyboard every control gets a focus and axe reports nothing", async () => {
  const user = userEvent.setup();
  open("/settings?q=ket%20noi");
  const seen: string[] = [];
  for (let step = 0; step < 32; step += 1) {
    await user.tab();
    const now = document.activeElement as HTMLElement;
    seen.push(now.getAttribute("aria-label") ?? now.textContent ?? "");
  }
  const order = ["Tìm trong cài đặt", "Nhóm cài đặt", "Chung và giao diện", "Nhật ký thao tác", "Kết nối mỗi file"];
  let from = 0;
  const at = order.map((name) => (from = seen.findIndex((s, i) => i >= from && s.includes(name))));
  expect(at.every((i) => i >= 0)).toBe(true);
  expect(at).toEqual([...at].sort((x, y) => x - y));
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});

test("AC4 axe reports nothing on a page of settings", async () => {
  open("/settings/capture");
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});
