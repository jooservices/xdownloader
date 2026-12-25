// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

// These tests look at the view alone; the frame around it has its own tests (AppFrame.test.tsx).
const views = routes.flatMap((route) => route.children ?? [route]);
import { full } from "./properties-model.test.ts";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;

beforeEach(() => {
  engine = startEngine();
  engine.downloads.set("a", full());
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  void store.apply({ kind: "removed", id: "a" });
  void store.apply({ kind: "removed", id: "gone" });
});

function open(address = "/downloads/a/settings") {
  const router = createMemoryRouter(views, { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const dialog = () => screen.findByRole("dialog", { name: "Thiết lập của lượt tải" });

async function opened() {
  const router = open();
  await dialog();
  await screen.findByDisplayValue("https://x.test/f.iso");
  return router;
}

test("AC1 the dialog shows the fields of the picture in its order and words", async () => {
  await opened();
  const labels = [...document.querySelectorAll("label, .setting-name, .mantine-Accordion-label")].map((n) => n.textContent);
  expect(labels.slice(0, 6)).toEqual(["Link", "Số kết nối", "Ưu tiên", "Giới hạn tốc độ", "Mạng và đăng nhập", "Khi xong, kiểm tra và ghi chú"]);
  expect(screen.getByText("Dán link mới nếu link cũ hết hạn. App so khớp trước khi nối tiếp.")).toBeTruthy();
  expect(screen.getByText("Để 0 thì app tự tìm mức tốt nhất")).toBeTruthy();
  expect(screen.getByText("File ưu tiên cao được tải trước")).toBeTruthy();
  expect(screen.getByRole("combobox", { name: "Ưu tiên" })).toHaveValue("Thường");
  expect(screen.getByRole("button", { name: "Hủy" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Lưu" })).toBeTruthy();
});

test("AC2 changing connections from 0 to 8 sends one PATCH with If-Match and closes", async () => {
  const user = userEvent.setup();
  const router = await opened();
  const field = screen.getByRole("textbox", { name: /Số kết nối/ });
  await user.clear(field);
  await user.type(field, "8");
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.patches).toHaveLength(1);
  expect(engine.patches[0]?.ifMatch).toBe('"4"');
  expect(engine.patches[0]?.body).toMatchObject({ plan: { connections: 8, bytes_per_sec: null, queue: "q1", priority: 0 } });
  expect(engine.patches[0]?.body).not.toHaveProperty("url");
});

test("Hủy sends nothing and closes", async () => {
  const user = userEvent.setup();
  const router = await opened();
  await user.click(screen.getByRole("button", { name: "Hủy" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.patches).toEqual([]);
});

test("AC3 a conflict shows the new values beside the typed ones and sends nothing again", async () => {
  const user = userEvent.setup();
  const router = await opened();
  engine.downloads.set("a", full({ revision: 9, url: "https://new.test/f.iso" }));
  engine.patchAnswers.push(412);
  const url = screen.getByRole("textbox", { name: /Link/ });
  await user.clear(url);
  await user.type(url, "https://mine.test/f.iso");
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  const alert = await screen.findByRole("alert");
  expect(within(alert).getByText("Lượt tải đã đổi ở nơi khác")).toBeTruthy();
  expect(within(alert).getByText("https://new.test/f.iso")).toBeTruthy();
  expect(within(alert).getByText("https://mine.test/f.iso")).toBeTruthy();
  expect(screen.getByRole("dialog")).toBeTruthy();
  expect(router.state.location.pathname).toBe("/downloads/a/settings");
  await new Promise((done) => setTimeout(done, 50));
  expect(engine.patches).toHaveLength(1);
  await user.click(screen.getByRole("button", { name: "Dùng giá trị mới" }));
  expect(screen.getByRole("textbox", { name: /Link/ })).toHaveValue("https://new.test/f.iso");
  expect(screen.queryByText("Lượt tải đã đổi ở nơi khác")).toBeNull();
});

test("AC3 saving again after a conflict is the choice of the user and uses the new revision", async () => {
  const user = userEvent.setup();
  await opened();
  engine.downloads.set("a", full({ revision: 9 }));
  engine.patchAnswers.push(412);
  const field = screen.getByRole("textbox", { name: /Số kết nối/ });
  await user.clear(field);
  await user.type(field, "2");
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  await screen.findByText("Lượt tải đã đổi ở nơi khác");
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(engine.patches).toHaveLength(2));
  expect(engine.patches[1]?.ifMatch).toBe('"9"');
});

test("AC4 when the engine does not answer the message shows, actions are off, the text stays", async () => {
  const user = userEvent.setup();
  await opened();
  const note = screen.getByRole("textbox", { name: /Số kết nối/ });
  await user.type(note, "5");
  store.setConnection("engine_stopped");
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Lưu" })).toBeDisabled();
  expect(screen.getByRole("textbox", { name: /Link/ })).toBeDisabled();
  expect(note).toHaveValue("5");
});

test("AC4 a dialog opened before the download is known says so too", async () => {
  store.setConnection("offline");
  open("/downloads/gone/settings");
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
});

test("a dialog of a download not yet read shows no message while the engine is up", async () => {
  engine.downloads.set("gone", full({ id: "gone" }));
  open("/downloads/gone/settings");
  await dialog();
  expect(screen.queryByText("Mất kết nối")).toBeNull();
  await screen.findByDisplayValue("https://x.test/f.iso");
});

test("a failed save shows the code and keeps the dialog and the input", async () => {
  const user = userEvent.setup();
  await opened();
  engine.patchAnswers.push(422);
  const field = screen.getByRole("textbox", { name: /Số kết nối/ });
  await user.type(field, "3");
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  expect(await screen.findByText("Không lưu được. Mã lỗi: test.422")).toBeTruthy();
  expect(field).toHaveValue("3");
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(engine.patches).toHaveLength(2));
});

test("a field that cannot be read stops the save with its message", async () => {
  const user = userEvent.setup();
  await opened();
  await user.click(screen.getByRole("button", { name: "Mạng và đăng nhập" }));
  await user.type(screen.getByRole("textbox", { name: "Proxy riêng" }), "ftp://x");
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  expect(await screen.findByText("Proxy phải có dạng http://máy:cổng, hoặc để trống")).toBeTruthy();
  expect(engine.patches).toEqual([]);
});

test("network and after fields reach the PATCH", async () => {
  const user = userEvent.setup();
  engine.lists.lanes = [{ id: "l1", name: "WAN phụ" }];
  engine.lists.credentials = [{ id: "c1", site: "a.test", user: "u" }];
  await opened();
  await user.click(screen.getByRole("button", { name: "Mạng và đăng nhập" }));
  await user.click(screen.getByRole("combobox", { name: "Đường mạng" }));
  await user.click(await screen.findByText("WAN phụ"));
  await user.click(screen.getByRole("combobox", { name: "Đăng nhập" }));
  await user.click(await screen.findByText("a.test (u)"));
  await user.type(screen.getByRole("textbox", { name: "Header và cookie" }), "A: b");
  await user.click(screen.getByRole("button", { name: "Khi xong, kiểm tra và ghi chú" }));
  await user.type(screen.getByRole("textbox", { name: "SHA-256" }), "ff");
  await user.click(screen.getByRole("checkbox", { name: "Dừng hàng đợi sau file này" }));
  await user.click(screen.getByRole("combobox", { name: "Khi tải xong" }));
  await user.click(await screen.findByText("Tắt máy"));
  await user.type(screen.getByLabelText("Ghi chú"), "hi");
  fireEvent.change(screen.getByLabelText("Bắt đầu lúc"), { target: { value: "2027-01-02T03:04" } });
  await user.click(screen.getByRole("combobox", { name: "Ưu tiên" }));
  await user.click(await screen.findByText("Cao"));
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(engine.patches).toHaveLength(1));
  expect(engine.patches[0]?.body).toMatchObject({
    note: "hi",
    plan: { priority: 1 },
    extras: {
      lane: "l1",
      credential: "c1",
      headers: [{ name: "A", value: "b" }],
      checksum: { algorithm: "sha256", value: "ff" },
      stop_queue_after: true,
      when_done: "shut_down",
      start_at: new Date("2027-01-02T03:04").toISOString(),
    },
  });
});

test("the slider moves the limit and its end is no limit", async () => {
  const user = userEvent.setup();
  await opened();
  const slider = screen.getByRole("slider", { name: "Giới hạn tốc độ" });
  expect(slider).toHaveAttribute("aria-valuenow", "100");
  slider.focus();
  await user.keyboard("{ArrowLeft}");
  expect(slider).toHaveAttribute("aria-valuenow", "99");
  await user.click(screen.getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(engine.patches).toHaveLength(1));
  expect(engine.patches[0]?.body).toMatchObject({ plan: { bytes_per_sec: 99_000_000 } });
});

test("AC5 with a keyboard every control gets focus in reading order and axe reports nothing", async () => {
  const user = userEvent.setup();
  await opened();
  const seen: string[] = [];
  for (let step = 0; step < 14; step += 1) {
    await user.tab();
    const now = document.activeElement as HTMLElement;
    const label = (now as HTMLInputElement).labels?.[0]?.textContent;
    seen.push(now.getAttribute("aria-label") ?? label ?? now.textContent ?? "");
  }
  const order = ["Link", "Số kết nối", "Ưu tiên", "Giới hạn tốc độ", "Mạng và đăng nhập", "Khi xong, kiểm tra và ghi chú", "Hủy", "Lưu"];
  const at = order.map((name) => seen.findIndex((s) => s.includes(name)));
  expect(at.every((i) => i >= 0)).toBe(true);
  expect(at).toEqual([...at].sort((a, b) => a - b));
  await user.keyboard("{Enter}");
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});
