// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { MantineProvider } from "@mantine/core";
import { theme, variables } from "@xdownloader/design";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ACCENTS } from "../data/index.ts";
import { store } from "../data/store.ts";
import { replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";
import { pages } from "../views/settings/pages.tsx";
import { v48 } from "../views/settings/pages/v48.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

const [TEAL, , , ORANGE] = ACCENTS;
const base = { language: "vi", theme: "system", accent: TEAL, text_size: "normal", speed_unit: "MB/s", mode: "simple", columns: [], toolbar: ["add", "pause_all"], sound: false, ask_before_adding: true, notify_when_done: true, ask_before_removing: true };
type Seen = { method: string; body: unknown };
let seen: Seen[];
let current: Record<string, unknown>;
let patchAnswer: (body: Record<string, unknown>) => Response;
let readable: boolean;

beforeEach(() => {
  seen = [];
  current = { ...base };
  readable = true;
  patchAnswer = (body) => replyJson((current = { ...current, ...body }));
  startEngine().listing(() => replyJson({ items: [], next: null, total: 0 }));
  store.setConnection("open");
  const engine = globalThis.fetch;
  vi.stubGlobal("fetch", async (request: Request) => {
    if (new URL(request.url).pathname !== "/api/v1/me/preferences") {
      return engine(request);
    }
    const text = await request.text();
    seen.push({ method: request.method, body: text === "" ? undefined : JSON.parse(text) });
    if (request.method === "GET") {
      return readable ? replyJson(current) : replyProblem(500);
    }
    return patchAnswer(JSON.parse(text));
  });
});

afterEach(cleanup);

function open(address = "/settings/general") {
  const router = createMemoryRouter(routes, { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
}

const patches = () => seen.filter((s) => s.method === "PATCH").map((s) => s.body);
const ready = () => waitFor(() => expect(screen.getByRole("switch", { name: "Hỏi khi xóa" })).toBeEnabled());

test("V48 replaces the static general page and keeps its path and words", () => {
  expect(pages[0]).toBe(v48);
  expect(v48.id).toBe("general");
  expect(v48.words).toEqual(["settings.general.t2", "settings.general.t25"]);
  const ids = v48.groups.flatMap((g) => g.rows.map((r) => r.id));
  expect(new Set(ids).size).toBe(11);
});

test("the controls show the preferences that the engine has", async () => {
  open();
  await ready();
  expect(screen.getByRole("radio", { name: "Tiếng Việt" })).toBeChecked();
  expect(screen.getByRole("radio", { name: "Theo máy" })).toBeChecked();
  expect(screen.getByRole("radio", { name: "Vừa" })).toBeChecked();
  expect(screen.getByRole("radio", { name: "Đơn giản" })).toBeChecked();
  expect(screen.getByRole("radio", { name: "MB/s" })).toBeChecked();
  expect(screen.getByLabelText("Màu nhấn", { selector: "input" })).toHaveValue("Xanh dầu");
  expect(screen.getByRole("switch", { name: "Hỏi trước khi tải" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "Âm thanh" })).not.toBeChecked();
  const bar = screen.getByRole("group", { name: "Nút trên thanh công cụ" });
  expect(within(bar).getAllByRole("switch").map((s) => [s.getAttribute("aria-label") ?? s.parentElement?.textContent, (s as HTMLInputElement).checked])).toHaveLength(6);
  expect(within(bar).getByRole("switch", { name: "Dừng tất cả" })).toBeChecked();
  expect(within(bar).getByRole("switch", { name: "Hẹn giờ" })).not.toBeChecked();
  expect(within(bar).getByRole("switch", { name: "Xóa" })).not.toBeChecked();
});

test("each change is one PATCH with one field", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("radio", { name: "Tối" }));
  await user.click(screen.getByRole("radio", { name: "Lớn" }));
  await user.click(screen.getByRole("radio", { name: "Đầy đủ" }));
  await user.click(screen.getByRole("radio", { name: "Mbit/s" }));
  await user.click(screen.getByRole("switch", { name: "Âm thanh" }));
  await user.click(screen.getByRole("switch", { name: "Báo khi tải xong" }));
  await user.click(screen.getByRole("switch", { name: "Hỏi trước khi tải" }));
  await user.click(screen.getByRole("switch", { name: "Hỏi khi xóa" }));
  await user.click(screen.getByRole("radio", { name: "English" }));
  expect(patches()).toEqual([
    { theme: "dark" },
    { text_size: "large" },
    { mode: "full" },
    { speed_unit: "Mbit/s" },
    { sound: true },
    { notify_when_done: false },
    { ask_before_adding: false },
    { ask_before_removing: false },
    { language: "en" },
  ]);
});

test("the accent has four choices and is saved with its API value", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByLabelText("Màu nhấn", { selector: "input" }));
  const names = (await screen.findAllByText(/./, { selector: "[role=option] span" })).map((o) => o.textContent);
  expect(names.slice(-4)).toEqual(["Xanh dầu", "Xanh dương", "Tím", "Cam"]);
  await user.click(screen.getByText("Cam", { selector: "[role=option] span" }));
  expect(patches()).toEqual([{ accent: ORANGE }]);
});

test("a toolbar switch sends the whole list in the order of the API", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("switch", { name: "Hẹn giờ" }));
  await user.click(screen.getByRole("switch", { name: "Thêm link" }));
  await user.click(screen.getByRole("switch", { name: "Tiếp tục tất cả" }));
  expect(patches()).toEqual([
    { toolbar: ["add", "pause_all", "schedule"] },
    { toolbar: ["pause_all", "schedule"] },
    { toolbar: ["pause_all", "resume_all", "schedule"] },
  ]);
});

test("a refusal is shown with its code and the control keeps the old value", async () => {
  const user = userEvent.setup();
  patchAnswer = () => replyProblem(422, "setting.invalid");
  open();
  await ready();
  await user.click(screen.getByRole("switch", { name: "Âm thanh" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Không lưu được. Mã lỗi: setting.invalid");
  expect(screen.getByRole("switch", { name: "Âm thanh" })).not.toBeChecked();
  patchAnswer = (body) => replyJson((current = { ...current, ...body }));
  await user.click(screen.getByRole("switch", { name: "Âm thanh" }));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  expect(screen.getByRole("switch", { name: "Âm thanh" })).toBeChecked();
});

test("a version conflict is shown as an old revision", async () => {
  const user = userEvent.setup();
  patchAnswer = () => replyProblem(412, "revision.old");
  open();
  await ready();
  await user.click(screen.getByRole("switch", { name: "Âm thanh" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
});

test("AC3 the controls are locked until the preferences are known and while the engine does not answer", async () => {
  readable = false;
  open();
  expect(await screen.findByRole("switch", { name: "Âm thanh" })).toBeDisabled();
  expect(screen.getByRole("radio", { name: "English" })).toBeDisabled();
  cleanup();
  readable = true;
  open();
  await ready();
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByRole("switch", { name: "Âm thanh" })).toBeDisabled();
  expect(screen.getByRole("radio", { name: "Tối" })).toBeDisabled();
  expect(within(screen.getByRole("group", { name: "Nút trên thanh công cụ" })).getByRole("switch", { name: "Hẹn giờ" })).toBeDisabled();
});

test("AC4 axe reports nothing and the keyboard reaches every control in reading order", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
  const names: string[] = [];
  for (let step = 0; step < 70; step += 1) {
    await user.tab();
    const now = document.activeElement as HTMLElement;
    names.push(now.getAttribute("aria-label") ?? now.closest("label")?.textContent ?? now.getAttribute("name") ?? now.textContent ?? "");
  }
  const order = ["Tiếng Việt", "Theo máy", "Màu nhấn", "Vừa", "Đơn giản", "MB/s", "Thêm link", "Hỏi trước khi tải", "Báo khi tải xong", "Âm thanh", "Hỏi khi xóa"];
  let from = 0;
  const at = order.map((name) => (from = names.findIndex((s, i) => i >= from && s.includes(name))));
  expect(at.every((i) => i >= 0)).toBe(true);
  expect(at).toEqual([...at].sort((x, y) => x - y));
});

test("in English the page speaks English", async () => {
  const router = createMemoryRouter(routes, { initialEntries: ["/settings/general"] });
  render(
    <MantineProvider theme={theme} cssVariablesResolver={variables}>
      <LanguageProvider language="en">
        <RouterProvider router={router} />
      </LanguageProvider>
    </MantineProvider>,
  );
  expect(await screen.findByRole("radio", { name: "Light" })).toBeTruthy();
  expect(screen.getByLabelText("Accent colour", { selector: "input" })).toBeTruthy();
});

test("the choices are applied to the running page at once", async () => {
  const user = userEvent.setup();
  open();
  await ready();
  await user.click(screen.getByRole("radio", { name: "Tối" }));
  await waitFor(() => expect(document.documentElement.dataset.mantineColorScheme).toBe("dark"));
  await user.click(screen.getByRole("radio", { name: "Lớn" }));
  await waitFor(() => expect(document.documentElement.dataset.textSize).toBe("large"));
  await user.click(screen.getByLabelText("Màu nhấn", { selector: "input" }));
  await user.click(await screen.findByText("Cam", { selector: "[role=option] span" }));
  await waitFor(() => expect(document.documentElement.dataset.accent).toBe(ORANGE));
  await user.click(screen.getByRole("radio", { name: "English" }));
  expect(await screen.findByRole("radio", { name: "Light" })).toBeTruthy();
  expect(document.documentElement.lang).toBe("en");
});
