// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import axe from "axe-core";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BridgeError } from "../bridge/port.ts";
import { PopupDownloads } from "./PopupDownloads.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({ call: vi.fn() }));

vi.mock("../bridge/port.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../bridge/port.ts")>()),
  call: mocks.call,
}));

const MB = 1_000_000;
const row = (id: string, name: string, desired: "running" | "paused", done: number, size: number | null) => ({ id, name, state: desired, desired_state: desired, done, size });

let rows: ReturnType<typeof row>[];
let speed: unknown;
let failure: unknown;
let writeFailure: unknown;
let language: string;
let chromeApi: { i18n: { getUILanguage: () => string }; runtime: { sendMessage: ReturnType<typeof vi.fn> }; tabs: { create: ReturnType<typeof vi.fn> } };

beforeEach(() => {
  rows = [row("a", "ubuntu.iso", "running", 3_660 * MB, 5_900 * MB), row("b", "bunny.mp4", "running", 218 * MB, 642 * MB), row("c", "data.xlsx", "paused", 5 * MB, null)];
  speed = { bytes_per_sec: 80_100_000 };
  failure = undefined;
  writeFailure = undefined;
  language = "vi";
  mocks.call.mockImplementation(async (method: string, path: string) => {
    if (method === "GET" && failure !== undefined) throw failure;
    if (method === "GET" && path === "/summary") return speed;
    if (method === "GET" && path.startsWith("/downloads")) return { items: rows, next: null, total: rows.length };
    if (method === "GET" && path === "/health") return { status: "ok" };
    if (writeFailure !== undefined) throw writeFailure;
    return {};
  });
  chromeApi = {
    i18n: { getUILanguage: () => language },
    runtime: { sendMessage: vi.fn(async () => ({ origin: "http://127.0.0.1:17480" })) },
    tabs: { create: vi.fn(async () => ({ id: 9 })) },
  };
  vi.stubGlobal("chrome", chromeApi);
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  mocks.call.mockReset();
});

async function settle(): Promise<void> {
  await act(async () => {
    for (let step = 0; step < 6; step += 1) await Promise.resolve();
  });
}

async function shown(): Promise<void> {
  render(<PopupDownloads />);
  await settle();
}

describe("V65 the downloads in the popup, and V04 the menu of the icon", () => {
  it("AC1 shows the total speed, the running files with their percent and a button each", async () => {
    await shown();
    expect(screen.getByText("80,1 MB/s")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "2 file đang tải" })).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "ubuntu.iso" })).toHaveAttribute("aria-valuenow", "62");
    expect(screen.getByRole("progressbar", { name: "data.xlsx" })).not.toHaveAttribute("aria-valuenow");
    expect(screen.getByText("chưa rõ dung lượng")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Tạm dừng ubuntu.iso" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Tiếp tục data.xlsx" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Tạm dừng tất cả" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Mở app" })).toBeEnabled();
  });

  it("AC2 says the same in English", async () => {
    language = "en";
    rows = [row("a", "ubuntu.iso", "running", 1, 2)];
    await shown();
    expect(screen.getByText("80.1 MB/s")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "1 file downloading" })).toBeInTheDocument();
    rows.push(row("b", "b.iso", "running", 1, 2));
    cleanup();
    await shown();
    expect(screen.getByRole("heading", { name: "2 files downloading" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Pause all" })).toBeInTheDocument();
  });

  it("AC3 pausing or resuming one file sends only its desired state and reads the list again", async () => {
    await shown();
    fireEvent.click(screen.getByRole("button", { name: "Tạm dừng ubuntu.iso" }));
    await settle();
    fireEvent.click(screen.getByRole("button", { name: "Tiếp tục data.xlsx" }));
    await settle();
    expect(mocks.call).toHaveBeenCalledWith("PATCH", "/downloads/a", { desired_state: "paused" });
    expect(mocks.call).toHaveBeenCalledWith("PATCH", "/downloads/c", { desired_state: "running" });
  });

  it("AC4 pause all stops what runs, and with everything paused the button resumes all", async () => {
    await shown();
    fireEvent.click(screen.getByRole("button", { name: "Tạm dừng tất cả" }));
    await settle();
    expect(mocks.call).toHaveBeenCalledWith("POST", "/operations", { action: "pause", filter: "state:running" });
    rows = rows.map((entry) => ({ ...entry, desired_state: "paused" as const }));
    cleanup();
    await shown();
    expect(screen.getByRole("heading", { name: "Đã tạm dừng" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Tiếp tục tất cả" }));
    await settle();
    expect(mocks.call).toHaveBeenCalledWith("POST", "/operations", { action: "resume", filter: "state:paused" });
  });

  it("AC5 with no file it says so and has nothing to pause", async () => {
    rows = [];
    await shown();
    expect(screen.getByRole("heading", { name: "Đang tải" })).toBeInTheDocument();
    expect(screen.getByText("Không có file nào đang tải")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Tạm dừng tất cả" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Mở app" })).toBeEnabled();
  });

  it("AC6 a speed that is not known is a dash, not zero", async () => {
    speed = {};
    await shown();
    expect(screen.getByText("—")).toBeInTheDocument();
    expect(screen.queryByText(/0,0 MB\/s/)).toBeNull();
  });

  it("AC7 while the list is read it says so, and an app that does not answer locks the buttons but keeps Mở app", async () => {
    vi.useFakeTimers();
    mocks.call.mockImplementation(() => new Promise(() => undefined));
    render(<PopupDownloads />);
    expect(screen.getByRole("status")).toHaveTextContent("Đang đọc danh sách");
    expect(screen.queryByText("Không có file nào đang tải")).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    expect(screen.queryByText("Không có file nào đang tải")).toBeNull();
    expect(screen.getByRole("button", { name: "Tạm dừng tất cả" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Mở app" })).toBeEnabled();
  });

  it("AC8 when the app goes away the list stays and every change is locked, and Mở app opens the app", async () => {
    vi.useFakeTimers();
    await shown();
    failure = new BridgeError("engine.not_started");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    expect(screen.getByText("ubuntu.iso")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Tạm dừng ubuntu.iso" })).toBeDisabled();
    failure = undefined;
    fireEvent.click(screen.getByRole("button", { name: "Mở app" }));
    await settle();
    expect(chromeApi.tabs.create).toHaveBeenCalledWith({ url: "http://127.0.0.1:17480/" });
  });

  it("AC9 the list is read again every five seconds and a reply after the popup closed is dropped", async () => {
    vi.useFakeTimers();
    await shown();
    rows = [row("z", "new.iso", "running", 1, 10)];
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(screen.getByText("new.iso")).toBeInTheDocument();
    cleanup();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
  });

  it("AC9b an answer or a failure that comes after the popup closed changes nothing", async () => {
    for (const ok of [true, false]) {
      const releases: Array<() => void> = [];
      mocks.call.mockImplementation(() => new Promise((resolve, reject) => void releases.push(() => (ok ? resolve({}) : reject(new Error("late"))))));
      render(<PopupDownloads />);
      cleanup();
      releases.forEach((release) => release());
      await settle();
      expect(screen.queryByRole("alert")).toBeNull();
    }
  });

  it("AC10 a change that fails says so in one sentence, and one that finds the app off locks the buttons", async () => {
    await shown();
    writeFailure = new Error("http.500");
    fireEvent.click(screen.getByRole("button", { name: "Tạm dừng ubuntu.iso" }));
    await settle();
    expect(screen.getByRole("alert")).toHaveTextContent("Không đổi được trạng thái");
    expect(screen.getByRole("button", { name: "Tạm dừng ubuntu.iso" })).toBeEnabled();
    writeFailure = new BridgeError("engine.not_started");
    fireEvent.click(screen.getByRole("button", { name: "Tạm dừng ubuntu.iso" }));
    await settle();
    expect(screen.getByText("Không thể kết nối tới app")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Tạm dừng ubuntu.iso" })).toBeDisabled();
  });

  it("AC11 axe reports nothing", async () => {
    await shown();
    const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
    expect(result.violations.map((violation) => violation.id)).toEqual([]);
  });
});
