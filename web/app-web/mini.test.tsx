// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ACCENTS } from "../data/index.ts";
import { store } from "../data/store.ts";
import { download, replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;
let ask: boolean;
let running: ReturnType<typeof download>[];
let prefsHang = false;
let prefsRelease: () => void = () => undefined;
let unit = "MB/s";

const prefs = () => ({ language: "vi", theme: "light", accent: ACCENTS[0], text_size: "normal", speed_unit: unit, mode: "full", columns: [], toolbar: [], sound: false, ask_before_adding: ask, notify_when_done: true, ask_before_removing: true });
const counts = { all: 3, running: 3, queued: 0, paused: 0, completed: 0, attention: 0 };

function names() {
  return ["Ubuntu 24.04.iso", "Big Buck Bunny.mp4", "blender.msi"];
}

beforeEach(() => {
  ask = true;
  prefsHang = false;
  unit = "MB/s";
  engine = startEngine();
  store.setConnection("open");
  running = names().map((name, at) => download(`m${at}`, 1, { name, state: "running", done: 10 + at * 10, size: 100 }));
  engine.listing(() => replyJson({ items: running, next: null, total: running.length }));
  const inner = globalThis.fetch;
  vi.stubGlobal("fetch", (request: Request) => {
    const path = new URL(request.url).pathname;
    if (path === "/api/v1/summary") return Promise.resolve(replyJson({ bytes_per_sec: 76_400_000, counts }));
    if (path === "/api/v1/me/preferences") return prefsHang ? new Promise<Response>((resolve) => void (prefsRelease = () => resolve(replyJson(prefs())))) : Promise.resolve(replyJson(prefs()));
    return inner(request);
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  stubRequest();
});

function open() {
  const router = createMemoryRouter(routes, { initialEntries: ["/mini"] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
}

async function ready() {
  open();
  await screen.findByText("Ubuntu 24.04.iso");
  await screen.findByText("76,4 MB/s");
}

const drop = (text: string, type = "text/plain") => fireEvent.drop(screen.getByText("Thả link vào đây").closest("div") as HTMLElement, { dataTransfer: { getData: (t: string) => (t === type ? text : "") } });

test("AC1 the small window shows the total speed, the three running files and a place for links", async () => {
  await ready();
  expect(screen.getByRole("region", { name: "Cửa sổ nhỏ" })).toBeTruthy();
  expect(screen.getAllByRole("progressbar")).toHaveLength(3);
  expect(screen.getByRole("progressbar", { name: "Big Buck Bunny.mp4" })).toHaveAttribute("aria-valuenow", "20");
  expect(screen.getByText("Thả link vào đây")).toBeTruthy();
  expect(screen.getByRole("textbox", { name: "Hoặc dán link" })).toBeEnabled();
  expect(screen.queryByRole("button", { name: "Nổi trên cửa sổ khác" })).toBeNull();
});

test("AC2 only three files are shown even when more run, and a file of unknown size has no percent", async () => {
  running.push(download("m3", 1, { name: "fourth.bin", state: "running", done: 5, size: null }), download("m4", 1, { name: "fifth.bin", state: "running", done: 5, size: null }));
  engine.listing(() => replyJson({ items: running, next: null, total: running.length }));
  await ready();
  expect(screen.getAllByRole("progressbar")).toHaveLength(3);
  expect(screen.queryByText("fourth.bin")).toBeNull();
  cleanup();
  running.splice(0, 3);
  engine.listing(() => replyJson({ items: running, next: null, total: running.length }));
  await ready().catch(() => undefined);
  expect((await screen.findAllByText("chưa rõ dung lượng")).length).toBe(2);
  expect(screen.getAllByRole("progressbar")[0]).not.toHaveAttribute("aria-valuenow");
});

test("AC3 waiting for the list, an empty list and a list that cannot be read", async () => {
  engine.listing(() => replyProblem(500, "engine.broken"));
  open();
  expect(await screen.findByText(/engine\.broken/)).toBeTruthy();
  cleanup();
  engine.listing(() => {
    throw new TypeError("no answer");
  });
  open();
  expect(await screen.findByText(/engine\.unreachable/)).toBeTruthy();
  cleanup();
  engine.listing(() => replyJson({ items: [], next: null, total: 0 }));
  open();
  expect(await screen.findByText("Không có file nào đang tải.")).toBeTruthy();
});

test("AC4 a link dropped while asking is on goes to the add dialog, one or many", async () => {
  const opened = vi.spyOn(window, "open").mockReturnValue(null);
  await ready();
  drop("https://a.test/x.zip");
  expect(opened).toHaveBeenLastCalledWith("/downloads/add?link=https%3A%2F%2Fa.test%2Fx.zip", "_blank", "noopener");
  drop("https://a.test/1 https://a.test/2", "text/uri-list");
  expect(opened).toHaveBeenLastCalledWith("/downloads/add/many?link=https%3A%2F%2Fa.test%2F1%0Ahttps%3A%2F%2Fa.test%2F2", "_blank", "noopener");
  expect(engine.created).toEqual([]);
});

test("AC5 a link dropped while asking is off starts the download with no dialog", async () => {
  ask = false;
  const opened = vi.spyOn(window, "open").mockReturnValue(null);
  await ready();
  await act(async () => void (await new Promise((resolve) => setTimeout(resolve, 20))));
  drop("https://a.test/x.zip https://a.test/y.zip");
  expect(await screen.findByText("Đã thêm 2 link")).toBeTruthy();
  expect(engine.created.map((call) => call.body)).toEqual([{ url: "https://a.test/x.zip" }, { url: "https://a.test/y.zip" }]);
  expect(opened).not.toHaveBeenCalled();
});

test("AC4b a link dropped before the preferences are read is asked about, never started by itself", async () => {
  prefsHang = true;
  const opened = vi.spyOn(window, "open").mockReturnValue(null);
  await ready();
  drop("https://a.test/x.zip");
  expect(opened).toHaveBeenCalledTimes(1);
  expect(engine.created).toEqual([]);
  prefsRelease();
});

test("AC4c the speed follows the unit of the user and a running file shows its live speed", async () => {
  unit = "Mbit/s";
  store.setProgress([{ id: "m0", done: 90, size: 100, bytes_per_sec: 5_000_000, left_seconds: 2 }]);
  open();
  expect(await screen.findByText("90% · 40,0 Mbit/s")).toBeTruthy();
  expect(await screen.findByText("611,2 Mbit/s")).toBeTruthy();
});

test("AC6 something that is not a link says so and starts nothing", async () => {
  ask = false;
  await ready();
  drop("hello there");
  expect(await screen.findByRole("alert")).toHaveTextContent("Đây không phải là link");
  drop("");
  expect(screen.getByRole("alert")).toHaveTextContent("Đây không phải là link");
  expect(engine.created).toEqual([]);
  drop("https://a.test/ok.zip");
  await waitFor(() => expect(screen.queryByText("Đây không phải là link")).toBeNull());
});

test("AC7 a refused link shows the sentence of the engine and keeps nothing added", async () => {
  ask = false;
  engine.creating(() => replyProblem(422, "link.invalid"));
  await ready();
  await act(async () => void (await new Promise((resolve) => setTimeout(resolve, 20))));
  drop("https://a.test/x.zip");
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.queryByText(/Đã thêm/)).toBeNull();
});

test("AC8 the paste box is the keyboard way to add, and it empties after", async () => {
  ask = false;
  const user = userEvent.setup();
  await ready();
  await act(async () => void (await new Promise((resolve) => setTimeout(resolve, 20))));
  const add = screen.getByRole("button", { name: "Thêm" });
  expect(add).toBeDisabled();
  await user.type(screen.getByRole("textbox", { name: "Hoặc dán link" }), "https://a.test/paste.zip");
  expect(add).toBeEnabled();
  await user.click(add);
  expect(await screen.findByText("Đã thêm 1 link")).toBeTruthy();
  expect(screen.getByRole("textbox", { name: "Hoặc dán link" })).toHaveValue("");
});

test("AC9 dragging over the place marks it and leaving unmarks it", async () => {
  await ready();
  const place = screen.getByText("Thả link vào đây").closest("div") as HTMLElement;
  fireEvent.dragOver(place);
  expect(place).toHaveClass("mini-drop-over");
  fireEvent.dragLeave(place);
  expect(place).not.toHaveClass("mini-drop-over");
});

test("AC10 without a connection the box and the buttons stop, and a drop does nothing", async () => {
  ask = false;
  await ready();
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByRole("textbox", { name: "Hoặc dán link" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Thêm" })).toBeDisabled();
  drop("https://a.test/x.zip");
  expect(engine.created).toEqual([]);
  expect(screen.queryByRole("alert", { name: "" })?.textContent ?? "").not.toContain("Đây không phải");
});

test("AC11 axe reports nothing", async () => {
  await ready();
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((violation) => violation.id)).toEqual([]);
});

type Fake = { document: Document; close: ReturnType<typeof vi.fn>; fire(name: string): void };

function floatingWindow(): Fake {
  const root = globalThis.document.createElement("div");
  const head = root.appendChild(globalThis.document.createElement("div"));
  const body = root.appendChild(globalThis.document.createElement("div"));
  globalThis.document.body.append(root);
  const document = { documentElement: root, head, body, createElement: (tag: string) => globalThis.document.createElement(tag === "link" ? "span" : tag) } as unknown as Document;
  const listeners = new Map<string, () => void>();
  return { document, close: vi.fn(), fire: (name: string) => listeners.get(name)?.(), addEventListener: (name: string, fn: () => void) => void listeners.set(name, fn) } as unknown as Fake;
}

test("AC12 where the browser has picture-in-picture the button floats the window with the look of the app", async () => {
  const user = userEvent.setup();
  document.documentElement.setAttribute("data-accent", String(ACCENTS[0]));
  vi.spyOn(document, "styleSheets", "get").mockReturnValue([
    { href: "https://app.test/app.css", cssRules: [] },
    { href: null, cssRules: [{ cssText: ".x { color: red }" }] },
  ] as unknown as StyleSheetList);
  const pip = floatingWindow();
  const requestWindow = vi.fn(async () => pip as unknown as Window);
  vi.stubGlobal("documentPictureInPicture", { requestWindow });
  await ready();
  await user.click(screen.getByRole("button", { name: "Nổi trên cửa sổ khác" }));
  await waitFor(() => expect(requestWindow).toHaveBeenCalledWith({ width: 340, height: 460 }));
  expect(await within(pip.document.body).findByText("Ubuntu 24.04.iso")).toBeTruthy();
  expect(within(pip.document.body).getByText("Thả link vào đây")).toBeTruthy();
  expect(pip.document.documentElement.getAttribute("data-accent")).toBe(String(ACCENTS[0]));
  expect((pip.document.head.querySelector("span") as unknown as HTMLLinkElement).href).toBe("https://app.test/app.css");
  expect(pip.document.head.querySelector("style")?.textContent).toBe(".x { color: red }");
  expect(screen.getByText("Cửa sổ nhỏ đang nổi trên màn hình.")).toBeTruthy();
  const page = screen.getByRole("main");
  expect(within(page).queryByRole("region", { name: "Cửa sổ nhỏ" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Đưa về trang" }));
  expect(pip.close).toHaveBeenCalled();
  expect(await within(screen.getByRole("main")).findByRole("region", { name: "Cửa sổ nhỏ" })).toBeTruthy();
});

test("AC13 a window that the user closes brings the small window back, and the window closes with the page", async () => {
  const user = userEvent.setup();
  const pip = floatingWindow();
  vi.stubGlobal("documentPictureInPicture", { requestWindow: async () => pip as unknown as Window });
  await ready();
  await user.click(screen.getByRole("button", { name: "Nổi trên cửa sổ khác" }));
  await screen.findByText("Cửa sổ nhỏ đang nổi trên màn hình.");
  act(() => pip.fire("pagehide"));
  expect(await screen.findByRole("region", { name: "Cửa sổ nhỏ" })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Nổi trên cửa sổ khác" }));
  await screen.findByText("Cửa sổ nhỏ đang nổi trên màn hình.");
  cleanup();
  expect(pip.close).toHaveBeenCalled();
});

test("AC14 a browser that refuses the window gets one sentence and the button stays", async () => {
  const user = userEvent.setup();
  vi.stubGlobal("documentPictureInPicture", { requestWindow: async () => Promise.reject(new DOMException("no", "NotAllowedError")) });
  await ready();
  await user.click(screen.getByRole("button", { name: "Nổi trên cửa sổ khác" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Không mở được cửa sổ nổi");
  expect(screen.getByRole("region", { name: "Cửa sổ nhỏ" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Nổi trên cửa sổ khác" })).toBeEnabled();
});
