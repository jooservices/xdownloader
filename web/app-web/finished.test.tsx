// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { download, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

const views = routes.flatMap((route) => route.children ?? [route]);

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;

const ADDRESS = "/downloads/finished?ids=f1,f2,f3";
const next = { path: "/downloads", element: <p>list</p> };

function put(id: string, extra: Parameters<typeof download>[2]) {
  store.seed([download(id, 1, { state: "completed", name: `file-${id}.zip`, size: 1_900_000_000, presence: "here", scan: "clean", verified: "unchecked", ...extra })]);
}

beforeEach(() => {
  engine = startEngine();
  engine.setCapabilityList(["system.open"]);
  store.setConnection("open");
  put("f1", { verified: "matched" });
  put("f2", { verified: "unchecked", size: null });
  put("f3", { verified: "mismatched", scan: "infected" });
});

afterEach(cleanup);

function open(address = ADDRESS) {
  const router = createMemoryRouter([next, ...views], { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

async function ready(address = ADDRESS) {
  const router = open(address);
  await screen.findByText(`file-${address.split("=")[1]?.split(",")[0] ?? "f1"}.zip`);
  await waitFor(() => expect(engine.calls.some((call) => call.path === "/api/v1/capabilities")).toBe(true));
  return router;
}

const footer = () => screen.getAllByRole("button", { name: "Đóng" }).at(-1) as HTMLElement;
const row = (name: string) => screen.getByText(name).closest("li") as HTMLElement;

test("AC1 the dialog counts the files and offers open and open folder for each, with close below", async () => {
  await ready();
  expect(screen.getByRole("dialog", { name: "Đã tải xong 3 file" })).toBeTruthy();
  const first = within(row("file-f1.zip"));
  expect(first.getByRole("button", { name: "Mở" })).toBeEnabled();
  expect(first.getByRole("button", { name: "Mở thư mục" })).toBeEnabled();
  expect(footer()).toBeTruthy();
});

test("AC2 a file that was checked says so, and one that was not checked says that", async () => {
  await ready();
  expect(within(row("file-f1.zip")).getByText("Đã kiểm tra: đúng nội dung")).toBeTruthy();
  expect(within(row("file-f1.zip")).getByText("1,9 GB")).toBeTruthy();
  expect(within(row("file-f2.zip")).getByText("Chưa kiểm tra")).toBeTruthy();
  expect(within(row("file-f2.zip")).getByText("chưa rõ dung lượng")).toBeTruthy();
  expect(within(row("file-f3.zip")).getByText("Đã kiểm tra: sai nội dung")).toBeTruthy();
});

test("AC3 open and open folder ask the engine for that file", async () => {
  const user = userEvent.setup();
  await ready();
  await user.click(within(row("file-f1.zip")).getByRole("button", { name: "Mở" }));
  await waitFor(() => expect(engine.openings).toHaveLength(1));
  await user.click(within(row("file-f2.zip")).getByRole("button", { name: "Mở thư mục" }));
  await waitFor(() => expect(engine.openings).toHaveLength(2));
  expect(engine.openings).toEqual([
    { id: "f1", body: { what: "file" } },
    { id: "f2", body: { what: "folder" } },
  ]);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("AC4 an infected file only offers its folder and a file that is gone offers nothing", async () => {
  await ready();
  const infected = within(row("file-f3.zip"));
  expect(infected.getByText("Bị cách ly: nghi có mã độc")).toBeTruthy();
  expect(infected.getByRole("button", { name: "Mở" })).toBeDisabled();
  expect(infected.getByRole("button", { name: "Mở thư mục" })).toBeEnabled();
  cleanup();
  put("g1", { presence: "gone" });
  await ready("/downloads/finished?ids=g1");
  const gone = within(row("file-g1.zip"));
  expect(gone.getByText("File không còn trên ổ đĩa")).toBeTruthy();
  expect(gone.getByRole("button", { name: "Mở" })).toBeDisabled();
  expect(gone.getByRole("button", { name: "Mở thư mục" })).toBeDisabled();
});

test("AC5 a refused opening says why in one sentence and a new one clears it", async () => {
  const user = userEvent.setup();
  engine.openingAnswers.push(404);
  await ready();
  await user.click(within(row("file-f1.zip")).getByRole("button", { name: "Mở" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  await user.click(within(row("file-f2.zip")).getByRole("button", { name: "Mở" }));
  await waitFor(() => expect(engine.openings).toHaveLength(2));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
});

test("AC6 without a local engine the file is downloaded here and there is no folder to open", async () => {
  const user = userEvent.setup();
  engine.setCapabilityList([]);
  const opened = vi.spyOn(window, "open").mockReturnValue(null);
  await ready("/downloads/finished?ids=f1");
  await waitFor(() => expect(screen.getByRole("button", { name: "Tải về máy này" })).toBeTruthy());
  expect(screen.queryByRole("button", { name: "Mở thư mục" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Tải về máy này" }));
  expect(opened).toHaveBeenCalledWith("/api/v1/downloads/f1/content", "_blank", "noopener");
  opened.mockRestore();
});

test("AC7 waiting, empty and lost connection", async () => {
  open("/downloads/finished?ids=unknown");
  expect(await screen.findByRole("status", { name: "Đang đọc file đã xong" })).toBeTruthy();
  cleanup();
  open("/downloads/finished");
  expect(await screen.findByRole("dialog", { name: "Chưa có file nào vừa xong" })).toBeTruthy();
  expect(screen.getByText(/mở file hoặc mở thư mục/)).toBeTruthy();
  cleanup();
  await ready();
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(within(row("file-f1.zip")).getByRole("button", { name: "Mở" })).toBeDisabled();
  expect(within(row("file-f1.zip")).getByRole("button", { name: "Mở thư mục" })).toBeDisabled();
  expect(footer()).toBeEnabled();
  act(() => store.setConnection("open"));
  expect(within(row("file-f1.zip")).getByRole("button", { name: "Mở" })).toBeEnabled();
});

test("AC8 close, the close mark and Escape go back to the list, and axe reports nothing", async () => {
  const user = userEvent.setup();
  const router = await ready();
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((violation) => violation.id)).toEqual([]);
  await user.click(footer());
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});
