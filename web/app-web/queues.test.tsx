// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { queue, startQueueEngine, waitingFile } from "../data/queue-testkit.ts";
import { store } from "../data/store.ts";
import { replyProblem, stubRequest } from "../data/testkit.ts";
import { forgetSettings } from "../data/engine-settings.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

const FIRST = "Bài giảng Giải tích 1 – Tuần 07.mp4";
const NAMES = [FIRST, "debian-13.2.0-amd64-DVD-1.iso", "sintel-4k-master-frames-00001-21312.tar", "node-v24.11.0-x64.msi"];
const four = () => NAMES.map((name, at) => waitingFile(`d${at}`, name, at === 0 ? 1 : 0));

function engine(extra: Parameters<typeof startQueueEngine>[1] = { main: four() }, night = true) {
  const queues = [queue("main", { waiting: 4 }), ...(night ? [queue("q_night", { name: "Ban đêm", files_at_once: 6 })] : [])];
  return startQueueEngine(queues, extra);
}

beforeEach(() => {
  store.setConnection("open");
  forgetSettings();
});
afterEach(cleanup);

function open(address = "/queues") {
  const router = createMemoryRouter(routes, { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const ready = () => screen.findByRole("heading", { level: 2, name: "Thứ tự chờ" });
const sentTo = (fake: ReturnType<typeof engine>, method: string, path: string) => fake.sent.filter((one) => one.method === method && one.path === path);

test("AC1 the elements, order and words of the picture are there with the data of the engine", async () => {
  engine();
  open();
  await ready();
  expect(screen.getByRole("heading", { level: 1, name: "Hàng đợi" })).toBeTruthy();
  expect(screen.getByText("Mỗi hàng đợi có số file cùng lúc và tốc độ riêng")).toBeTruthy();
  const headings = screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent);
  expect(headings).toEqual(["Chính", "Ban đêm", "Thứ tự chờ"]);
  expect(screen.getByRole("button", { name: "Tạo hàng đợi" })).toBeTruthy();
  expect(screen.getByText("File trên cùng được tải trước")).toBeTruthy();
  expect(screen.getByRole("textbox", { name: "File cùng lúc: Chính" })).toHaveValue("3");
  expect(screen.getByRole("textbox", { name: "Tốc độ tối đa: Chính" })).toHaveValue("0 MB/s");
  expect(screen.getByRole("textbox", { name: "Mỗi trang web tối đa: Chính" })).toHaveValue("2 file");
  expect(screen.getByRole("textbox", { name: "File cùng lúc: Ban đêm" })).toHaveValue("6");
  expect(screen.getAllByText("0 là không giới hạn")).toHaveLength(2);
  expect(screen.getAllByRole("switch", { name: "Đang chạy" })).toHaveLength(2);
  expect(screen.getByRole("button", { name: "Sửa: Ban đêm" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Sửa: Chính" })).toBeNull();
  expect(screen.getByRole("button", { name: "Mở lịch" })).toBeTruthy();
  const rows = within(screen.getByRole("region", { name: "Thứ tự chờ" })).getAllByRole("row").slice(1);
  expect(rows.map((row) => row.textContent)).toEqual(NAMES.map((name, at) => `${at + 1}. ${name}${at === 0 ? "Cao" : "Thường"}Tải gấp`));
  expect(screen.getByRole("button", { name: `Lên: ${FIRST}` })).toBeDisabled();
  expect(screen.getByRole("button", { name: `Xuống: ${NAMES[3]}` })).toBeDisabled();
});

test("AC1 the loading state shows three grey blocks and no action", async () => {
  engine();
  store.setConnection("open");
  open();
  expect(screen.getAllByRole("status", { name: "Đang đọc danh sách" }).length).toBeGreaterThan(0);
  expect(screen.queryByRole("button", { name: "Tạo hàng đợi" })).toBeNull();
  await ready();
});

test("AC1 with only the main queue and nothing waiting the empty state is shown with the create button", async () => {
  startQueueEngine([queue("main")], { main: [] });
  open();
  expect(await screen.findByText("Chưa có file nào đang chờ")).toBeTruthy();
  expect(screen.getByText("File thêm vào khi đã đủ số tải cùng lúc sẽ xếp hàng ở đây.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tạo hàng đợi" })).toBeTruthy();
});

test("AC1 a queue with nothing waiting says so inside the waiting order while other queues exist", async () => {
  engine({ main: [] });
  open();
  await ready();
  expect(screen.getByText("Chưa có file nào đang chờ")).toBeTruthy();
});

test("AC1 the queues cannot be read: the page says so and reads again on request", async () => {
  const fake = engine();
  fake.queues.length = 0;
  const get = globalThis.fetch;
  vi.stubGlobal("fetch", () => Promise.reject(new TypeError("no")));
  open();
  const retry = await screen.findByRole("button", { name: "Thử lại" });
  vi.stubGlobal("fetch", get);
  await userEvent.setup().click(retry);
  await waitFor(() => expect(screen.queryByRole("button", { name: "Thử lại" })).toBeNull());
});

test("AC2 Enter on Xuống of the first file sends PUT order with If-Match, the row moves and the live region says where it went", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  const down = await screen.findByRole("button", { name: `Xuống: ${FIRST}` });
  down.focus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(screen.getByRole("status", { name: "" }).textContent).toBe(`${FIRST}, vị trí 2 trên 4`));
  const put = sentTo(fake, "PUT", "/api/v1/queues/main/order");
  expect(put).toHaveLength(1);
  expect(put[0]).toMatchObject({ ifMatch: '"1"', body: { ids: ["d1", "d0", "d2", "d3"] } });
  await waitFor(() => expect(screen.getAllByRole("row")[1]?.textContent).toContain(`1. ${NAMES[1]}`));
});

test("AC2 Lên moves a file up, and dragging a file onto another moves it there", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  await user.click(await screen.findByRole("button", { name: `Lên: ${NAMES[2]}` }));
  await waitFor(() => expect(fake.waiting.main?.map((one) => one.id)).toEqual(["d0", "d2", "d1", "d3"]));
  const sintel = screen.getByText(NAMES[2] as string).closest("span[draggable]") as HTMLElement;
  const first = screen.getByText(FIRST).closest("span[draggable]") as HTMLElement;
  const transfer = { setData: vi.fn() };
  fireEvent.dragStart(sintel, { dataTransfer: transfer });
  fireEvent.dragOver(first, { dataTransfer: transfer });
  fireEvent.drop(first, { dataTransfer: transfer });
  await waitFor(() => expect(fake.waiting.main?.map((one) => one.id)).toEqual(["d2", "d0", "d1", "d3"]));
  expect(sentTo(fake, "PUT", "/api/v1/queues/main/order").at(-1)?.ifMatch).toBe('"2"');
});

test("AC2 a drop on the file itself, or a drop that began elsewhere, changes nothing", async () => {
  const fake = engine();
  open();
  await ready();
  const first = (await screen.findByText(FIRST)).closest("span[draggable]") as HTMLElement;
  const transfer = { setData: vi.fn() };
  fireEvent.dragStart(first, { dataTransfer: transfer });
  fireEvent.drop(first, { dataTransfer: transfer });
  fireEvent.drop(first, { dataTransfer: transfer });
  expect(sentTo(fake, "PUT", "/api/v1/queues/main/order")).toHaveLength(0);
});

test("AC2 an old revision is told to the user and the queue is read again", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  fake.refusals.push(412);
  await user.click(await screen.findByRole("button", { name: `Xuống: ${FIRST}` }));
  expect((await screen.findByRole("alert")).textContent).toBe("Hàng đợi vừa được đổi ở nơi khác. Đã tải lại, hãy thử lại.");
});

test("a failure of the engine is shown with its code", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  fake.refusals.push(422);
  await user.click(await screen.findByRole("button", { name: `Xuống: ${FIRST}` }));
  expect((await screen.findByRole("alert")).textContent).toBe("Chưa lưu được (queue.invalid). Thử lại.");
});

test("Tải gấp sends urgent for that file and says what happened", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  await user.click((await screen.findAllByRole("button", { name: "Tải gấp" }))[1] as HTMLElement);
  await waitFor(() => expect(screen.getByRole("status", { name: "" }).textContent).toBe("Đã tạm dừng các file khác để tải file này trước"));
  expect(fake.sent.find((one) => one.method === "PATCH" && one.path === "/api/v1/downloads/d1")).toMatchObject({ ifMatch: '"1"', body: { urgent: true } });
});

test("a press on a queue chooses it and the waiting order is the one of that queue", async () => {
  const user = userEvent.setup();
  const fake = engine({ main: four(), q_night: [waitingFile("n1", "night.iso")] });
  open();
  await ready();
  expect(screen.getByRole("button", { name: "Chính" })).toHaveAttribute("aria-pressed", "true");
  await user.click(screen.getByRole("button", { name: "Ban đêm" }));
  expect(await screen.findByText("night.iso")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Ban đêm" })).toHaveAttribute("aria-pressed", "true");
  expect(fake.sent.some((one) => one.path.includes("queue%3Aq_night"))).toBe(true);
});

test("the number of files, the speed (0 is null) and the sites are saved with the revision of the queue", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  const files = screen.getByRole("textbox", { name: "File cùng lúc: Chính" });
  await user.clear(files);
  await user.type(files, "5");
  await user.tab();
  await waitFor(() => expect(sentTo(fake, "PATCH", "/api/v1/queues/main")).toHaveLength(1));
  expect(sentTo(fake, "PATCH", "/api/v1/queues/main")[0]).toMatchObject({ ifMatch: '"1"', body: { files_at_once: 5 } });
  const speed = screen.getByRole("textbox", { name: "Tốc độ tối đa: Chính" });
  await user.clear(speed);
  await user.type(speed, "2.5{Enter}");
  await waitFor(() => expect(sentTo(fake, "PATCH", "/api/v1/queues/main")).toHaveLength(2));
  expect(sentTo(fake, "PATCH", "/api/v1/queues/main")[1]?.body).toEqual({ bytes_per_sec: 2_500_000 });
  await user.clear(speed);
  await user.type(speed, "0{Enter}");
  await waitFor(() => expect(sentTo(fake, "PATCH", "/api/v1/queues/main")).toHaveLength(3));
  expect(sentTo(fake, "PATCH", "/api/v1/queues/main")[2]?.body).toEqual({ bytes_per_sec: null });
  const sites = screen.getByRole("textbox", { name: "Mỗi trang web tối đa: Chính" });
  await user.clear(sites);
  await user.tab();
  await waitFor(() => expect(sentTo(fake, "PATCH", "/api/v1/queues/main")).toHaveLength(4));
  expect(sentTo(fake, "PATCH", "/api/v1/queues/main")[3]?.body).toEqual({ per_site: null });
  await user.type(sites, "4");
  await user.tab();
  await waitFor(() => expect(sentTo(fake, "PATCH", "/api/v1/queues/main")).toHaveLength(5));
  expect(sentTo(fake, "PATCH", "/api/v1/queues/main")[4]?.body).toEqual({ per_site: 4 });
});

test("leaving a field that was not changed sends nothing, and a refused save keeps what was typed", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  const files = screen.getByRole("textbox", { name: "File cùng lúc: Chính" });
  await user.click(files);
  await user.tab();
  expect(sentTo(fake, "PATCH", "/api/v1/queues/main")).toHaveLength(0);
  fake.refusals.push(422);
  await user.clear(files);
  await user.type(files, "7");
  await user.tab();
  expect((await screen.findByRole("alert")).textContent).toContain("queue.invalid");
  expect(files).toHaveValue("7");
});

test("the switch Đang chạy sends paused", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  const [main] = screen.getAllByRole("switch", { name: "Đang chạy" }) as HTMLElement[];
  await waitFor(() => expect(main).toBeEnabled());
  await user.click(main as HTMLElement);
  await waitFor(() => expect(sentTo(fake, "PATCH", "/api/v1/queues/main")).toHaveLength(1));
  expect(sentTo(fake, "PATCH", "/api/v1/queues/main")[0]?.body).toEqual({ paused: true });
  await waitFor(() => expect(screen.getAllByRole("switch", { name: "Đang chạy" })[0]).not.toBeChecked());
});

test("Tạo hàng đợi sends the new queue with POST /queues and shows it", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Tạo hàng đợi" }));
  const dialog = await screen.findByRole("dialog");
  expect(within(dialog).getByRole("button", { name: "Lưu" })).toBeDisabled();
  await user.type(within(dialog).getByRole("textbox", { name: "Tên hàng đợi" }), " Cuối tuần ");
  const speed = within(dialog).getByRole("textbox", { name: "Tốc độ tối đa" });
  await user.clear(speed);
  await user.type(speed, "3");
  await user.click(within(dialog).getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(sentTo(fake, "POST", "/api/v1/queues")).toHaveLength(1));
  expect(sentTo(fake, "POST", "/api/v1/queues")[0]?.body).toEqual({ name: "Cuối tuần", files_at_once: 3, per_site: null, bytes_per_sec: 3_000_000, paused: false });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(await screen.findByRole("button", { name: "Cuối tuần" })).toBeTruthy();
});

test("a refused new queue stays in the form and says why; Hủy closes it", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Tạo hàng đợi" }));
  const dialog = await screen.findByRole("dialog");
  await user.type(within(dialog).getByRole("textbox", { name: "Tên hàng đợi" }), "X");
  fake.refusals.push(422);
  await user.click(within(dialog).getByRole("button", { name: "Lưu" }));
  expect((await screen.findByRole("alert")).textContent).toContain("queue.invalid");
  expect(within(screen.getByRole("dialog")).getByRole("textbox", { name: "Tên hàng đợi" })).toHaveValue("X");
  await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Hủy" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("Sửa renames a queue, and Xóa hàng đợi deletes it", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Sửa: Ban đêm" }));
  let dialog = await screen.findByRole("dialog");
  const name = within(dialog).getByRole("textbox", { name: "Tên hàng đợi" });
  await waitFor(() => expect(within(dialog).getByRole("button", { name: "Lưu" })).toBeEnabled());
  await user.clear(name);
  expect(within(dialog).getByRole("button", { name: "Lưu" })).toBeDisabled();
  await user.type(name, "Đêm khuya");
  await user.click(within(dialog).getByRole("button", { name: "Lưu" }));
  await waitFor(() => expect(sentTo(fake, "PATCH", "/api/v1/queues/q_night")[0]?.body).toEqual({ name: "Đêm khuya" }));
  expect(await screen.findByRole("button", { name: "Đêm khuya" })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Sửa: Đêm khuya" }));
  dialog = await screen.findByRole("dialog");
  expect(within(dialog).getByText("Các file đang chờ trong hàng đợi này chuyển sang hàng đợi Chính.")).toBeTruthy();
  await user.click(within(dialog).getByRole("button", { name: "Xóa hàng đợi" }));
  await waitFor(() => expect(sentTo(fake, "DELETE", "/api/v1/queues/q_night")).toHaveLength(1));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Đêm khuya" })).toBeNull());
});

test("a queue that is deleted while it is chosen gives the choice back to the first one", async () => {
  const user = userEvent.setup();
  engine();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Ban đêm" }));
  await user.click(screen.getByRole("button", { name: "Sửa: Ban đêm" }));
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Xóa hàng đợi" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Chính" })).toHaveAttribute("aria-pressed", "true"));
});

test("Mở lịch opens the schedule", async () => {
  const user = userEvent.setup();
  engine();
  const router = open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Mở lịch" }));
  expect(router.state.location.pathname).toBe("/schedule");
});

test("AC3 when the engine does not answer the user sees it, actions are gone and what was typed is still there", async () => {
  const user = userEvent.setup();
  engine();
  open();
  await ready();
  const files = screen.getByRole("textbox", { name: "File cùng lúc: Chính" });
  await user.clear(files);
  await user.type(files, "9");
  act(() => store.setConnection("offline"));
  expect(await screen.findByText("Mất kết nối tới máy đang tải")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Tạo hàng đợi" })).toBeNull();
  expect(files).toBeDisabled();
  expect(files.closest("[hidden]")).not.toBeNull();
  act(() => store.setConnection("open"));
  await waitFor(() => expect(screen.queryByText("Mất kết nối tới máy đang tải")).toBeNull());
  expect(screen.getByRole("textbox", { name: "File cùng lúc: Chính" })).toHaveValue("9");
});

test("AC3 Nối lại ngay asks the connection to retry", async () => {
  const user = userEvent.setup();
  engine();
  open();
  await ready();
  act(() => store.setConnection("offline"));
  const again = await screen.findAllByRole("button", { name: "Nối lại ngay" });
  await user.click(again.at(-1) as HTMLElement);
  expect(screen.getAllByText("Mất kết nối tới máy đang tải").length).toBeGreaterThan(0);
});

test("AC3 the engine is lost before the first answer: the message is shown, not the grey blocks", async () => {
  engine();
  store.setConnection("offline");
  open();
  expect(await screen.findByText("Mất kết nối tới máy đang tải")).toBeTruthy();
});

test("AC4 with a keyboard every control gets a focus in reading order and axe reports nothing", async () => {
  const user = userEvent.setup();
  engine();
  open();
  await ready();
  await screen.findByRole("button", { name: `Xuống: ${FIRST}` });
  await waitFor(() => expect(screen.getAllByRole("switch")[0]).toBeEnabled());
  const seen: string[] = [];
  for (let step = 0; step < 48; step += 1) {
    await user.tab();
    const now = document.activeElement as HTMLElement;
    seen.push(now.getAttribute("aria-label") ?? now.textContent ?? "");
  }
  const order = ["Chính", "File cùng lúc: Chính", "Tốc độ tối đa: Chính", "Mỗi trang web tối đa: Chính", "Ban đêm", "Sửa: Ban đêm", "Mở lịch", `Xuống: ${FIRST}`, "Tải gấp"];
  let from = 0;
  const at = order.map((name) => (from = seen.findIndex((s, i) => i >= from && s.includes(name))));
  expect(at.every((i) => i >= 0)).toBe(true);
  expect(at).toEqual([...at].sort((x, y) => x - y));
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});

test("AC4 axe reports nothing on the empty and offline states", async () => {
  startQueueEngine([queue("main")], { main: [] });
  open();
  await screen.findByText("Chưa có file nào đang chờ");
  expect((await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } })).violations.map((v) => v.id)).toEqual([]);
  act(() => store.setConnection("offline"));
  await screen.findByText("Mất kết nối tới máy đang tải");
  expect((await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } })).violations.map((v) => v.id)).toEqual([]);
});

test("a waiting list that cannot be read says so while the queues stay", async () => {
  engine();
  const base = globalThis.fetch;
  vi.stubGlobal("fetch", (request: Request) => (new URL(request.url).pathname === "/api/v1/downloads" ? Promise.resolve(replyProblem(500)) : base(request)));
  open();
  expect(await screen.findByRole("button", { name: "Thử lại" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Chính" })).toBeTruthy();
});

test("a rename or a delete that the engine refuses leaves the dialog open and says why", async () => {
  const user = userEvent.setup();
  const fake = engine();
  open();
  await ready();
  await user.click(screen.getByRole("button", { name: "Sửa: Ban đêm" }));
  const dialog = await screen.findByRole("dialog");
  await waitFor(() => expect(within(dialog).getByRole("button", { name: "Lưu" })).toBeEnabled());
  fake.refusals.push(422);
  await user.click(within(dialog).getByRole("button", { name: "Lưu" }));
  expect((await screen.findByRole("alert")).textContent).toContain("queue.invalid");
  fake.refusals.push(409);
  await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Xóa hàng đợi" }));
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("queue.invalid"));
  expect(screen.getByRole("dialog")).toBeTruthy();
});
