// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import axe from "axe-core";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_POLICY, ENGINE_OFF_STORAGE_KEY, type CaptureMiss, type CapturePolicy } from "../../capture/policy.ts";
import { BridgeError } from "../../bridge/port.ts";
import { CANCELS_KEY, REFUSED_KEY } from "../../capture/cancels.ts";
import { NotCaught } from "./NotCaught.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  call: vi.fn(),
  headersFor: vi.fn(),
  captureKey: vi.fn(),
}));

vi.mock("../../bridge/port.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/port.ts")>()),
  call: mocks.call,
}));
vi.mock("../../capture/context.ts", () => ({ headersFor: mocks.headersFor }));
vi.mock("../../capture/key.ts", () => ({ captureKey: mocks.captureKey }));

const misses: CaptureMiss[] = [
  { at: "2026-12-31T00:02:00.000Z", link: "https://files.test/check.zip", page: "https://files.test/", name: "check.zip", site: "files.test", reason: "human_check" },
  { at: "2026-12-31T00:01:00.000Z", link: "https://bank.test/invoice.pdf", page: "https://bank.test/", name: "invoice.pdf", site: "bank.test", reason: "site" },
  { at: "2026-12-31T00:00:00.000Z", link: "https://files.test/report.docx", page: "https://files.test/", name: "report.docx", site: "files.test", reason: "small" },
  { at: "2026-12-30T23:59:00.000Z", link: "https://files.test/notes.zip", page: "https://files.test/", name: "notes.zip", site: "files.test", reason: "key" },
];

const engineOff: CaptureMiss = {
  at: "2026-12-31T00:03:00.000Z",
  link: "https://files.test/offline.zip",
  page: "https://files.test/",
  name: "offline.zip",
  site: "files.test",
  reason: "engine_off",
};

let policy: CapturePolicy;
let remoteMisses: CaptureMiss[];
let failRequests: boolean;
let hangRequests: boolean;
let policyFailure: unknown;
let missesFailure: unknown;
let invalidPolicy: boolean;
let invalidMisses: boolean;
let invalidPatch: boolean;
let patchFailure: unknown;
let captureFailure: unknown;
let deferRequests: boolean;
let deferredCallResolvers: (() => void)[];
let chromeApi: {
  i18n: { getUILanguage: () => string };
  tabs: { query: ReturnType<typeof vi.fn>; create: ReturnType<typeof vi.fn> };
  runtime: { sendMessage: ReturnType<typeof vi.fn>; openOptionsPage: ReturnType<typeof vi.fn> };
  storage: { session: { get: ReturnType<typeof vi.fn> }; local: { get: ReturnType<typeof vi.fn>; set: ReturnType<typeof vi.fn> } };
};
let localData: Record<string, unknown>;

function getReply(path: string): unknown {
  if (path === "/capture-policy") {
    if (policyFailure !== undefined) throw policyFailure;
    return invalidPolicy ? { revision: "bad" } : policy;
  }
  if (path === "/captures/missed?minutes=10") {
    if (missesFailure !== undefined) throw missesFailure;
    return invalidMisses ? { rows: remoteMisses } : remoteMisses;
  }
  if (path === "/health") return { status: "ok" };
  throw new Error(`unexpected GET ${path}`);
}

function patchReply(path: string, body?: unknown): unknown {
  if (path !== "/capture-policy") throw new Error(`unexpected PATCH ${path}`);
  if (patchFailure !== undefined) throw patchFailure;
  if (invalidPatch) return { revision: "bad" };
  policy = { ...policy, ...(body as Partial<CapturePolicy>), revision: policy.revision + 1 };
  return policy;
}

function postReply(path: string): unknown {
  if (path !== "/captures") throw new Error(`unexpected POST ${path}`);
  if (captureFailure !== undefined) throw captureFailure;
  return { id: "cap_1", state: "waiting", download_id: "dl_1", reason: null };
}

function replyFor(method: string, path: string, body?: unknown): unknown {
  if (failRequests) throw new Error("engine unavailable");
  if (hangRequests) return new Promise<never>(() => undefined);
  if (method === "GET") return getReply(path);
  if (method === "PATCH") return patchReply(path, body);
  if (method === "POST") return postReply(path);
  throw new Error(`unexpected ${method} ${path}`);
}

beforeEach(() => {
  policy = { ...DEFAULT_POLICY, skip_sites: ["bank.test"], types: ["zip"], revision: 7 };
  remoteMisses = misses;
  failRequests = false;
  hangRequests = false;
  policyFailure = undefined;
  missesFailure = undefined;
  invalidPolicy = false;
  invalidMisses = false;
  invalidPatch = false;
  patchFailure = undefined;
  captureFailure = undefined;
  deferRequests = false;
  deferredCallResolvers = [];
  mocks.call.mockImplementation(async (method: string, path: string, body?: unknown) => {
    if (deferRequests) return new Promise((resolve) => deferredCallResolvers.push(() => resolve(replyFor(method, path, body))));
    return replyFor(method, path, body);
  });
  mocks.headersFor.mockResolvedValue([{ name: "Referer", value: "https://files.test/" }]);
  mocks.captureKey.mockResolvedValue("capture-key");
  localData = {};
  chromeApi = {
    i18n: { getUILanguage: () => "vi" },
    tabs: {
      query: vi.fn(async () => [{ id: 4, url: "https://bank.test/inbox", incognito: false }]),
      create: vi.fn(async () => ({ id: 9 })),
    },
    runtime: { sendMessage: vi.fn(async () => ({ origin: "http://127.0.0.1:17480" })), openOptionsPage: vi.fn() },
    storage: {
      session: { get: vi.fn(async () => ({ [ENGINE_OFF_STORAGE_KEY]: [engineOff] })) },
      local: {
        get: vi.fn(async (key: string) => ({ [key]: localData[key] })),
        set: vi.fn(async (items: Record<string, unknown>) => void Object.assign(localData, items)),
      },
    },
  };
  vi.stubGlobal("chrome", chromeApi);
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

async function ready(): Promise<void> {
  const firstName = remoteMisses[0]?.name || engineOff.name;
  if (firstName === "") await screen.findByText("Không có link nào bị bỏ qua trong 10 phút qua");
  else await screen.findAllByText(firstName);
}

describe("V69 missed captures", () => {
  it("shows the current site switch and newest engine_off rows before the engine rows with readable reasons", async () => {
    render(<NotCaught />);
    await ready();

    const list = screen.getByRole("list");
    expect([...list.querySelectorAll("li")].map((item) => item.textContent)).toEqual([
      "offline.zipApp không chạyMở app",
      "check.zipTrang đòi xác minh người thậtMở để xác minh",
      "invoice.pdfTrang này trong danh sách bỏ quaBắt trang này",
      "report.docxNhỏ hơn mức 512 KBĐổi mức",
      "notes.zipBạn giữ phím Alt khi bấmTải bằng app",
    ]);
    expect(screen.getByRole("switch", { name: "Bắt link trên trang này" })).toHaveAttribute("aria-checked", "false");
    expect(list.textContent).not.toContain("human_check");
  });

  it("patches skip_sites with the revision it read from the one capture policy", async () => {
    render(<NotCaught />);
    await ready();
    fireEvent.click(screen.getByRole("button", { name: "Bắt trang này" }));

    await waitFor(() => expect(mocks.call).toHaveBeenCalledWith(
      "PATCH",
      "/capture-policy",
      { skip_sites: [] },
      [["If-Match", '"7"']],
    ));
    await waitFor(() => expect(screen.getByRole("switch", { name: "Bắt link trên trang này" })).toHaveAttribute("aria-checked", "true"));
  });

  it("toggles the active site from capturing to skipped through the same policy", async () => {
    policy = { ...policy, skip_sites: [] };
    render(<NotCaught />);
    await ready();
    const toggle = screen.getByRole("switch", { name: "Bắt link trên trang này" });
    expect(toggle).toHaveAttribute("aria-checked", "true");
    fireEvent.click(toggle);

    await waitFor(() => expect(mocks.call).toHaveBeenCalledWith(
      "PATCH",
      "/capture-policy",
      { skip_sites: ["bank.test"] },
      [["If-Match", '"7"']],
    ));
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "false"));
  });

  it("adds the missed type to the current policy when the user chooses always capture this type", async () => {
    remoteMisses = [{ ...misses[2]!, reason: "type" }];
    render(<NotCaught />);
    await ready();
    fireEvent.click(screen.getByRole("button", { name: "Luôn bắt loại này" }));

    await waitFor(() => expect(mocks.call).toHaveBeenCalledWith(
      "PATCH",
      "/capture-policy",
      { types: ["zip", "docx"] },
      [["If-Match", '"7"']],
    ));
  });

  it("hides the learn-type action when a missed filename has no extension", async () => {
    remoteMisses = [{ ...misses[0]!, name: "download", reason: "type" }];
    render(<NotCaught />);
    await ready();
    expect(screen.queryByRole("button", { name: "Luôn bắt loại này" })).not.toBeInTheDocument();
  });

  it("forces a miss through POST /captures with its page, browser headers and idempotency key", async () => {
    remoteMisses = [{ ...misses[3]!, reason: "private" }];
    chromeApi.tabs.query.mockResolvedValue([{ id: 4, url: "https://files.test/", incognito: true }]);
    render(<NotCaught />);
    await ready();
    fireEvent.click(screen.getByRole("button", { name: "Tải bằng app" }));

    await waitFor(() => expect(mocks.call).toHaveBeenCalledWith(
      "POST",
      "/captures",
      {
        link: "https://files.test/notes.zip",
        method: "GET",
        page: "https://files.test/",
        headers: [{ name: "Referer", value: "https://files.test/" }],
        size: null,
        name: "notes.zip",
        private: true,
        force: true,
      },
      [["Idempotency-Key", "capture-key"]],
    ));
    expect(mocks.headersFor).toHaveBeenCalledWith({
      url: "https://files.test/notes.zip",
      finalUrl: "https://files.test/notes.zip",
      referrer: "https://files.test/",
      incognito: true,
    });
  });

  it("uses the link as a fallback name when a forced miss has no filename", async () => {
    remoteMisses = [{ ...misses[3]!, name: "", reason: "private" }];
    render(<NotCaught />);
    await screen.findByText("https://files.test/notes.zip");
    fireEvent.click(screen.getByRole("button", { name: "Tải bằng app" }));

    await waitFor(() => expect(mocks.call).toHaveBeenCalledWith(
      "POST",
      "/captures",
      expect.objectContaining({ name: null, link: "https://files.test/notes.zip" }),
      [["Idempotency-Key", "capture-key"]],
    ));
  });

  it("opens the page for human verification, the capture settings for limits, and extension options for cookie permission", async () => {
    remoteMisses = [
      { ...misses[0]!, reason: "human_check" },
      { ...misses[0]!, link: "https://files.test/direct.zip", page: "", reason: "human_check" },
      { ...misses[2]!, reason: "small" },
      { ...misses[1]!, reason: "cookie" },
    ];
    render(<NotCaught />);
    await ready();
    fireEvent.click(screen.getAllByRole("button", { name: "Mở để xác minh" })[0]!);
    await waitFor(() => expect(chromeApi.tabs.create).toHaveBeenCalledWith({ url: "https://files.test/" }));
    fireEvent.click(screen.getAllByRole("button", { name: "Mở để xác minh" })[1]!);
    await waitFor(() => expect(chromeApi.tabs.create).toHaveBeenCalledWith({ url: "https://files.test/direct.zip" }));
    fireEvent.click(screen.getByRole("button", { name: "Đổi mức" }));
    await waitFor(() => expect(chromeApi.tabs.create).toHaveBeenCalledWith({ url: "http://127.0.0.1:17480/settings/capture" }));
    fireEvent.click(screen.getByRole("button", { name: "Mở tùy chọn" }));

    expect(chromeApi.runtime.openOptionsPage).toHaveBeenCalledOnce();
    expect(screen.getByText("Thiếu quyền cookie")).toBeInTheDocument();
  });

  it("opens the running app from an engine_off row using the host's reported origin", async () => {
    remoteMisses = [];
    render(<NotCaught />);
    await screen.findByText("offline.zip");
    fireEvent.click(screen.getByRole("button", { name: "Mở app" }));

    await waitFor(() => expect(mocks.call).toHaveBeenCalledWith("GET", "/health"));
    await waitFor(() => expect(chromeApi.runtime.sendMessage).toHaveBeenCalledWith({ type: "engine-origin" }));
    await waitFor(() => expect(chromeApi.tabs.create).toHaveBeenCalledWith({ url: "http://127.0.0.1:17480/" }));
  });

  it("shows an offline alert after five seconds and disables engine actions while keeping open app available", async () => {
    vi.useFakeTimers();
    render(<NotCaught />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByText("check.zip")).toBeInTheDocument();
    failRequests = true;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    expect(screen.getByRole("switch", { name: "Bắt link trên trang này" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Đổi mức" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Mở app" })).toBeEnabled();
  }, 15_000);

  it("does not add the existing cookie permission hint a second time", async () => {
    remoteMisses = [{ ...misses[0]!, reason: "cookie" }];
    render(<NotCaught />);
    await ready();
    expect(screen.getByText("Thiếu quyền cookie")).toBeInTheDocument();
    expect(screen.queryByText(/Grant the Cookie permission|cấp quyền Cookie/)).not.toBeInTheDocument();
  });

  it("shows the one-time-link reason without an action and supports English copy", async () => {
    remoteMisses = [{ ...misses[0]!, reason: "once" }];
    chromeApi.i18n.getUILanguage = () => "en-US";
    render(<NotCaught />);
    await ready();

    expect(screen.getByRole("heading", { name: "Not captured in the last 10 minutes" })).toBeInTheDocument();
    expect(screen.getByText("This link works only once")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open to verify" })).not.toBeInTheDocument();
  });

  it("does not enable the per-site switch when the active tab has no website host", async () => {
    chromeApi.tabs.query.mockResolvedValue([{ id: 4, url: "chrome://settings" }]);
    render(<NotCaught />);
    await ready();
    expect(screen.getByRole("switch", { name: "Bắt link trên trang này" })).toBeDisabled();
  });

  it("shows an empty state when both engine and session have no missed rows", async () => {
    remoteMisses = [];
    chromeApi.storage.session.get.mockResolvedValue({ [ENGINE_OFF_STORAGE_KEY]: [] });
    render(<NotCaught />);
    await screen.findByText("Không có link nào bị bỏ qua trong 10 phút qua");
    expect(screen.getByText("Không có link nào bị bỏ qua trong 10 phút qua")).toBeInTheDocument();
    expect(screen.queryByRole("list")).not.toBeInTheDocument();
  });

  it("uses English when extension and browser language are unavailable", async () => {
    vi.stubGlobal("chrome", { ...chromeApi, i18n: undefined });
    vi.stubGlobal("navigator", {});
    remoteMisses = [{ ...misses[0]!, reason: "once" }];
    render(<NotCaught />);
    await screen.findByText("check.zip");
    expect(screen.getByRole("heading", { name: "Not captured in the last 10 minutes" })).toBeInTheDocument();
  });

  it("updates and restores the existing color scheme preference", async () => {
    document.documentElement.setAttribute("data-mantine-color-scheme", "dark");
    let matches = false;
    let onChange: (() => void) | undefined;
    const removeListener = vi.fn();
    vi.stubGlobal("matchMedia", () => ({
      get matches() { return matches; },
      addEventListener: (_event: string, listener: () => void) => { onChange = listener; },
      removeEventListener: removeListener,
    }));
    const view = render(<NotCaught />);
    await ready();
    expect(document.documentElement).toHaveAttribute("data-mantine-color-scheme", "light");
    matches = true;
    act(() => onChange?.());
    expect(document.documentElement).toHaveAttribute("data-mantine-color-scheme", "dark");
    view.unmount();
    expect(removeListener).toHaveBeenCalledOnce();
    expect(document.documentElement).toHaveAttribute("data-mantine-color-scheme", "dark");
    document.documentElement.removeAttribute("data-mantine-color-scheme");
  });

  it("keeps the popup mounted safely when its initial engine requests finish after close", async () => {
    deferRequests = true;
    const view = render(<NotCaught />);
    await waitFor(() => expect(deferredCallResolvers).toHaveLength(2));
    view.unmount();
    await act(async () => {
      deferredCallResolvers.forEach((resolve) => resolve());
      await Promise.resolve();
      await Promise.resolve();
    });
  });

  it("keeps session rows visible when policy loading fails and marks engine actions offline", async () => {
    policyFailure = new Error("policy unavailable");
    render(<NotCaught />);
    await screen.findByText("offline.zip");
    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    expect(screen.getByRole("button", { name: "Đổi mức" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Mở app" })).toBeEnabled();
  });

  it("reports a malformed misses response as offline while retaining valid session rows", async () => {
    invalidMisses = true;
    render(<NotCaught />);
    await screen.findByText("offline.zip");
    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
  });

  it("uses a failed active tab query as an empty site context", async () => {
    chromeApi.tabs.query.mockRejectedValue(new Error("tabs unavailable"));
    render(<NotCaught />);
    await ready();
    expect(screen.getByRole("switch", { name: "Bắt link trên trang này" })).toBeDisabled();
  });

  it("works without session storage and ignores an unavailable policy on disabled actions", async () => {
    vi.stubGlobal("chrome", { ...chromeApi, storage: undefined });
    invalidPolicy = true;
    render(<NotCaught />);
    await screen.findByText("invoice.pdf");
    const unskip = screen.getByRole("button", { name: "Bắt trang này" });
    expect(unskip).toBeDisabled();
    unskip.removeAttribute("disabled");
    fireEvent.click(unskip);
    expect(mocks.call).not.toHaveBeenCalledWith("PATCH", "/capture-policy", expect.anything(), expect.anything());
  });

  it("retains existing rows when only the missed capture endpoint fails", async () => {
    vi.useFakeTimers();
    render(<NotCaught />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByText("check.zip")).toBeInTheDocument();
    missesFailure = new Error("misses unavailable");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByText("check.zip")).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
  }, 15_000);

  it("reports stale, invalid, engine-off, and generic policy update errors", async () => {
    remoteMisses = [{ ...misses[2]!, reason: "type" }];
    render(<NotCaught />);
    await ready();

    patchFailure = new Error("revision.old");
    fireEvent.click(screen.getByRole("button", { name: "Luôn bắt loại này" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Cài đặt đã thay đổi. Hãy thử lại."));

    patchFailure = "unavailable";
    fireEvent.click(screen.getByRole("button", { name: "Luôn bắt loại này" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không lưu được thay đổi"));

    patchFailure = undefined;
    invalidPatch = true;
    fireEvent.click(screen.getByRole("button", { name: "Luôn bắt loại này" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không lưu được thay đổi"));

    invalidPatch = false;
    patchFailure = new BridgeError("engine.not_started");
    fireEvent.click(screen.getByRole("button", { name: "Luôn bắt loại này" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app"));
  });

  it("reports a failed forced capture and opens the app offline when its origin is unknown", async () => {
    remoteMisses = [{ ...misses[3]!, reason: "private" }];
    render(<NotCaught />);
    await ready();
    captureFailure = new BridgeError("engine.not_started");
    fireEvent.click(screen.getByRole("button", { name: "Tải bằng app" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app"));

    captureFailure = undefined;
    chromeApi.runtime.sendMessage.mockResolvedValue(undefined);
    fireEvent.click(screen.getByRole("button", { name: "Mở app" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app"));
  });

  it("shows the save error when a forced capture fails for a non-engine reason", async () => {
    remoteMisses = [{ ...misses[3]!, reason: "private" }];
    render(<NotCaught />);
    await ready();
    captureFailure = new Error("request rejected");
    fireEvent.click(screen.getByRole("button", { name: "Tải bằng app" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không lưu được thay đổi"));
  });

  it("has visible focus styling and no WCAG 2.2 AA axe findings", async () => {
    render(<NotCaught />);
    await ready();
    const buttons = screen.getAllByRole("button");
    buttons[0]?.focus();
    expect(document.activeElement).toBe(buttons[0]);
    expect(buttons[0]).toHaveFocus();
    const report = await axe.run(document.body, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] } });
    expect(report.violations).toEqual([]);
  });

  it("times out an engine request that never answers and keeps the engine_off action active", async () => {
    vi.useFakeTimers();
    hangRequests = true;
    render(<NotCaught />);
    await act(async () => vi.advanceTimersByTimeAsync(5_000));
    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    expect(screen.getByRole("button", { name: "Mở app" })).toBeEnabled();
  }, 15_000);
});

describe("V69 offer to skip a site after two cancels", () => {
  const two = (site = "bank.test") => [{ site, at: Date.now() - 1_000 }, { site, at: Date.now() - 2_000 }];

  beforeEach(() => {
    policy = { ...policy, skip_sites: [] };
  });

  it("AC1 asks after two cancels and Đừng bắt nữa adds the site to skip_sites", async () => {
    localData[CANCELS_KEY] = two();
    render(<NotCaught />);
    await ready();
    expect(screen.getByRole("region", { name: /bank\.test/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Đừng bắt nữa" }));

    await waitFor(() => expect(mocks.call).toHaveBeenCalledWith(
      "PATCH",
      "/capture-policy",
      { skip_sites: ["bank.test"] },
      [["If-Match", '"7"']],
    ));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Đừng bắt nữa" })).not.toBeInTheDocument());
  });

  it("AC1 remembers a no, so the box does not come back", async () => {
    localData[CANCELS_KEY] = two();
    const first = render(<NotCaught />);
    await ready();
    fireEvent.click(screen.getByRole("button", { name: "Giữ bắt" }));
    await waitFor(() => expect(localData[REFUSED_KEY]).toEqual(["bank.test"]));
    expect(screen.queryByRole("button", { name: "Đừng bắt nữa" })).not.toBeInTheDocument();
    first.unmount();

    render(<NotCaught />);
    await ready();
    expect(screen.queryByRole("button", { name: "Đừng bắt nữa" })).not.toBeInTheDocument();
    expect(mocks.call).not.toHaveBeenCalledWith("PATCH", expect.anything(), expect.anything(), expect.anything());
  });

  it("AC2 does not offer again when two more cancels happen after a no", async () => {
    localData[REFUSED_KEY] = ["bank.test"];
    localData[CANCELS_KEY] = two();
    render(<NotCaught />);
    await ready();
    expect(screen.queryByRole("button", { name: "Đừng bắt nữa" })).not.toBeInTheDocument();
  });

  it("does not offer for one cancel, old cancels, another site or a site already skipped", async () => {
    localData[CANCELS_KEY] = [{ site: "bank.test", at: Date.now() }, ...two("other.test"), { site: "bank.test", at: Date.now() - 11 * 60_000 }];
    const view = render(<NotCaught />);
    await ready();
    expect(screen.queryByRole("button", { name: "Đừng bắt nữa" })).not.toBeInTheDocument();
    view.unmount();

    localData[CANCELS_KEY] = two();
    policy = { ...policy, skip_sites: ["bank.test"] };
    render(<NotCaught />);
    await ready();
    expect(screen.queryByRole("button", { name: "Đừng bắt nữa" })).not.toBeInTheDocument();
  });

  it("does not offer when the engine cannot be reached", async () => {
    localData[CANCELS_KEY] = two();
    failRequests = true;
    render(<NotCaught />);
    await screen.findByRole("alert");
    expect(screen.queryByRole("button", { name: "Đừng bắt nữa" })).not.toBeInTheDocument();
  });

  it("keeps the box and shows the error when saving the skip fails", async () => {
    localData[CANCELS_KEY] = two();
    patchFailure = new Error("nope");
    render(<NotCaught />);
    await ready();
    fireEvent.click(screen.getByRole("button", { name: "Đừng bắt nữa" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không lưu được thay đổi");
    expect(screen.getByRole("button", { name: "Đừng bắt nữa" })).toBeInTheDocument();
  });

  it("speaks English and works without local storage", async () => {
    chromeApi.i18n.getUILanguage = () => "en";
    localData[CANCELS_KEY] = two();
    const view = render(<NotCaught />);
    await screen.findByRole("button", { name: "Stop capturing" });
    expect(screen.getByRole("button", { name: "Keep capturing" })).toBeInTheDocument();
    view.unmount();

    vi.stubGlobal("chrome", { ...chromeApi, storage: { session: chromeApi.storage.session } });
    render(<NotCaught />);
    await screen.findByText("Not captured in the last 10 minutes");
    expect(screen.queryByRole("button", { name: "Stop capturing" })).not.toBeInTheDocument();
  });
});
