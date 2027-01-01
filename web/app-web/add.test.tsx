// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { WAIT_MS } from "../data/add.ts";
import { store } from "../data/store.ts";
import { download, probe, replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { routes } from "./routes.tsx";

// These tests look at the view alone; the frame around it has its own tests (AppFrame.test.tsx).
const views = routes.flatMap((route) => route.children ?? [route]);

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;
const LINK = "https://download.blender.org/release/Blender5.0/blender-5.0.1-windows-x64.msi";

beforeEach(() => {
  engine = startEngine();
  engine.lists.roots = [
    { id: "r1", path: "/volume1/Tai ve/Phan mem", writable: true, default: true },
    { id: "r2", path: "/volume1/Video", writable: true, default: false },
    { id: "r3", path: "/volume1/Locked", writable: false, default: false },
  ];
  engine.lists.queues = [
    { id: "q1", name: "Chính" },
    { id: "q2", name: "Ban đêm" },
  ];
  engine.lists.lanes = [{ id: "ln1", name: "WAN phụ" }];
  engine.probing(() =>
    replyJson(probe({ name: "blender-5.0.1-windows-x64.msi", size: 378_000_000, free_bytes: 1_800_000_000_000, content_type: null })),
  );
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

// The views of the next steps are other tickets; a stand-in route shows where the dialog sends the user.
const next = { path: "/downloads/add/:step", element: <p>next</p> };

function open(address = "/downloads/add") {
  const router = createMemoryRouter([next, ...views], { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

const dialog = () => screen.findByRole("dialog", { name: "Thêm link" });
const field = () => screen.getByRole("textbox", { name: /Link/ });
const pasted = `/downloads/add?link=${encodeURIComponent(LINK)}`;

async function opened(address = pasted) {
  const router = open(address);
  await dialog();
  return router;
}

async function readyLine(user: ReturnType<typeof userEvent.setup>) {
  const router = await opened();
  await screen.findByText(/378 MB/, undefined, { timeout: 3000 });
  return { router, user };
}

test("AC1 the dialog shows the elements of the picture in its order and words", async () => {
  await readyLine(userEvent.setup());
  expect(screen.getByText("Dán hoặc kéo thả link web, FTP, magnet, hoặc cả lệnh cURL")).toBeTruthy();
  expect(field()).toHaveValue(LINK);
  expect(screen.getByText("blender-5.0.1-windows-x64.msi")).toBeTruthy();
  expect(screen.getByText("378 MB · tải tiếp được · ổ đĩa còn 1,8 TB")).toBeTruthy();
  await waitFor(() => expect(screen.getByRole("combobox", { name: "Lưu vào" })).toHaveValue("/volume1/Tai ve/Phan mem"));
  expect(screen.getByRole("combobox", { name: "Hàng đợi" })).toHaveValue("Chính");
  const labels = [...document.querySelectorAll("label, .mantine-Accordion-label")].map((n) => n.textContent);
  expect(labels.slice(0, 4)).toEqual(["Link", "Lưu vào", "Hàng đợi", "Tùy chọn khác"]);
  expect(screen.getByText("Có nhiều link?")).toBeTruthy();
  const names = ["Thêm hàng loạt", "Quét cả trang web", "Đóng", "Để tải sau", "Tải ngay"];
  names.forEach((name) => expect(screen.getAllByRole("button", { name }).length).toBeGreaterThan(0));
  expect(screen.getByRole("button", { name: "Tải ngay" })).toHaveFocus();
});

test("Tải ngay sends the draft with one key and goes back to the list", async () => {
  const user = userEvent.setup();
  const { router } = await readyLine(user);
  await user.click(screen.getByRole("button", { name: "Tải ngay" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created).toHaveLength(1);
  expect(engine.created[0]?.key).toMatch(/^[0-9a-f-]{36}$/);
  expect(engine.created[0]?.body).toMatchObject({
    url: LINK,
    draft: "dr_1",
    desired_state: "running",
    target: { root: "r1", folder: "", name: null },
    plan: { queue: "q1", connections: null, priority: 0 },
  });
});

test("Để tải sau starts paused, with the folder, queue and options that were chosen", async () => {
  const user = userEvent.setup();
  const { router } = await readyLine(user);
  await waitFor(() => expect(screen.getByRole("combobox", { name: "Lưu vào" })).toHaveValue("/volume1/Tai ve/Phan mem"));
  await user.click(screen.getByRole("combobox", { name: "Lưu vào" }));
  await user.click(await screen.findByText("/volume1/Video"));
  await user.click(screen.getByRole("combobox", { name: "Hàng đợi" }));
  await user.click(await screen.findByText("Ban đêm"));
  await user.click(screen.getByText("Tùy chọn khác"));
  await user.type(screen.getByRole("textbox", { name: "Tên file" }), "mine.msi");
  await user.type(screen.getByRole("combobox", { name: "Nhãn" }), "3D{Enter}");
  await user.clear(screen.getByRole("textbox", { name: /Số kết nối/ }));
  await user.type(screen.getByRole("textbox", { name: /Số kết nối/ }), "4");
  await user.click(screen.getByRole("combobox", { name: "Tải bằng" }));
  await user.click(await screen.findByText("WAN phụ"));
  await user.type(screen.getByRole("textbox", { name: "SHA-256" }), "abc");
  await user.click(screen.getByRole("checkbox", { name: "Tải tuần tự để xem trước" }));
  engine.downloads.set("new", { id: "new", revision: 1, name: "n", state: "paused" } as never);
  await user.click(screen.getByRole("button", { name: "Để tải sau" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created[0]?.body).toMatchObject({
    desired_state: "paused",
    target: { root: "r2", name: "mine.msi" },
    plan: { queue: "q2", connections: 4 },
    extras: { lane: "ln1", checksum: { algorithm: "sha256", value: "abc" }, in_order: true },
  });
  expect(engine.patches[0]?.body).toEqual({ tags: ["3D"] });
});

test("without a pasted link the link field has the focus and nothing is asked", async () => {
  await opened("/downloads/add");
  expect(field()).toHaveFocus();
  expect(screen.queryByText("Link")).toBeTruthy();
  expect(engine.probes).toHaveLength(0);
  expect(screen.getByRole("button", { name: "Tải ngay" })).toBeDisabled();
});

test("a text that is not a link shows its error and asks nothing", async () => {
  const user = userEvent.setup();
  await opened("/downloads/add");
  await user.type(field(), "hello");
  expect(await screen.findByText("Chưa phải link tải được")).toBeTruthy();
  await new Promise((done) => setTimeout(done, WAIT_MS + 100));
  expect(engine.probes).toHaveLength(0);
});

const KINDS: [string, Record<string, unknown>, string, string][] = [
  ["page", { kind: "page", name: "download.blender.org" }, "Chọn file cần tải", "pick"],
  ["torrent", { kind: "torrent", name: "debian.torrent" }, "Xem torrent", "torrent"],
  ["duplicate", { duplicate_of: "dl_9", name: "vlc.exe" }, "Chọn cách xử lý", "duplicate"],
  ["exists", { exists: true, name: "vlc.exe" }, "Chọn cách xử lý", "duplicate"],
];

test.each(KINDS)("AC2 a link of kind %s shows its next step and does not start by itself", async (_kind, answer, button, path) => {
  engine.probing(() => replyJson(probe(answer)));
  const user = userEvent.setup();
  const router = await opened();
  const next = await screen.findByRole("button", { name: button }, { timeout: 3000 });
  expect(screen.getByRole("button", { name: "Tải ngay" })).toBeDisabled();
  await user.click(next);
  await waitFor(() => expect(router.state.location.pathname).toBe(`/downloads/add/${path}`));
  expect(router.state.location.search).toBe(`?link=${encodeURIComponent(LINK)}`);
});

test("the line of a page, a duplicate and an unknown size", async () => {
  engine.probing(() => replyJson(probe({ kind: "page", size: null, resumable: false, duplicate_of: "dl_1", name: "p" })));
  await opened();
  expect(await screen.findByText("Trang web · chưa rõ dung lượng · không tải tiếp được · ổ đĩa còn 2 MB", undefined, { timeout: 3000 })).toBeTruthy();
  expect(screen.getByText("File này đã có")).toBeTruthy();
});

test("AC3 an answer of an older text is ignored", async () => {
  const user = userEvent.setup();
  let late: (r: Response) => void = () => undefined;
  engine.probing((body) =>
    String(body.url).endsWith("/a")
      ? new Promise<Response>((resolve) => void (late = resolve))
      : replyJson(probe({ name: "b.iso", size: 5_000_000 })),
  );
  await opened("/downloads/add");
  await user.type(field(), "https://x.test/a");
  await waitFor(() => expect(engine.probes).toHaveLength(1), { timeout: 3000 });
  await user.type(field(), "{Backspace}b");
  await screen.findByText("b.iso", undefined, { timeout: 3000 });
  await act(async () => late(replyJson(probe({ name: "a.iso" }))));
  expect(screen.getByText("b.iso")).toBeTruthy();
  expect(screen.queryByText("a.iso")).toBeNull();
});

test("a probe that fails shows its code and keeps the text", async () => {
  engine.probing(() => replyProblem(502, "source.unreachable"));
  await opened();
  expect(await screen.findByText("Không kiểm tra được link. Mã lỗi: source.unreachable", undefined, { timeout: 3000 })).toBeTruthy();
  expect(field()).toHaveValue(LINK);
  expect(screen.getByRole("button", { name: "Tải ngay" })).toBeDisabled();
});

test("a refusal of the engine is shown and the dialog stays with the same key for a second try", async () => {
  const user = userEvent.setup();
  await readyLine(user);
  engine.creating(() => replyProblem(409, "file.exists"));
  await user.click(screen.getByRole("button", { name: "Tải ngay" }));
  expect(await screen.findByText("Không thêm được. Mã lỗi: file.exists")).toBeTruthy();
  expect(field()).toHaveValue(LINK);
  engine.creating(() => replyProblem(403, "gate.denied"));
  await user.click(screen.getByRole("button", { name: "Tải ngay" }));
  await waitFor(() => expect(engine.created).toHaveLength(2));
  expect(engine.created[1]?.key).toBe(engine.created[0]?.key);
});

test("the three links at the bottom and the close button go to their places", async () => {
  const user = userEvent.setup();
  const router = await opened("/downloads/add");
  await user.click(screen.getByRole("button", { name: "Thêm hàng loạt" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/add/many"));
  await router.navigate("/downloads/add");
  await user.click(await screen.findByRole("button", { name: "Quét cả trang web" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/add/scan"));
  await router.navigate("/downloads/add");
  await user.click((await screen.findAllByRole("button", { name: "Đóng" })).at(-1) as HTMLElement);
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("the cross of the dialog closes it", async () => {
  const user = userEvent.setup();
  const router = await opened("/downloads/add");
  await user.click(within(screen.getByRole("dialog")).getAllByRole("button", { name: "Đóng" })[0] as HTMLElement);
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("AC4 when the engine does not answer the message shows, actions stop and the text stays", async () => {
  const user = userEvent.setup();
  await readyLine(user);
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải ngay" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Để tải sau" })).toBeDisabled();
  expect(field()).toHaveValue(LINK);
  expect(field()).toBeDisabled();
  act(() => store.setConnection("open"));
  expect(screen.queryByText("Mất kết nối")).toBeNull();
  expect(screen.getByRole("button", { name: "Tải ngay" })).toBeEnabled();
});

test("AC5 with a keyboard every control gets focus in reading order and axe reports nothing", async () => {
  const user = userEvent.setup();
  await readyLine(user);
  const seen: string[] = [];
  for (let step = 0; step < 16; step += 1) {
    await user.tab();
    const now = document.activeElement as HTMLElement;
    const label = (now as HTMLInputElement).labels?.[0]?.textContent;
    seen.push(now.getAttribute("aria-label") ?? label ?? now.textContent ?? "");
  }
  const order = ["Link", "Lưu vào", "Hàng đợi", "Tùy chọn khác", "Thêm hàng loạt", "Quét cả trang web", "Đóng", "Để tải sau", "Tải ngay"];
  let from = 0;
  const at = order.map((name) => (from = seen.findIndex((s, i) => i >= from && s.includes(name))));
  expect(at.every((i) => i >= 0)).toBe(true);
  expect(at).toEqual([...at].sort((a, b) => a - b));
  const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false } } });
  expect(result.violations.map((v) => v.id)).toEqual([]);
});

// V22 -> V26: the qualities are the media items of a resolution, so the link is resolved before the dialog opens.
function mediaItem(height: number) {
  return {
    name: `Big Buck Bunny ${height}p`, link: `https://media.example.test/watch/bunny/${height}`, kind: "media", size: height * 1000, height,
    codec: "h264", fps: 30, version: null, platform: null, fits: true, checksum: false, language: null, seconds: 60, author: null,
    audio: [], subtitles: [], index: null, reason: null, released_at: null, prerelease: false, memory_bytes: null,
  };
}

function resolved(heights: number[], state = "done", failure: unknown = null) {
  return { id: "res_v", state, title: "Big Buck Bunny", page_url: null, items: heights.map(mediaItem), failure };
}

const MEDIA = { kind: "media", name: "Big Buck Bunny", content_type: "video/mp4" };

async function chooseQuality() {
  engine.probing(() => replyJson(probe(MEDIA)));
  const user = userEvent.setup();
  const router = await opened();
  await user.click(await screen.findByRole("button", { name: "Chọn chất lượng" }, { timeout: 3000 }));
  return router;
}

test("AC1 a link with three qualities opens the quality dialog for its resolution", async () => {
  engine.resolutions.set("res_v", resolved([1080, 720, 480]));
  engine.resolving(() => replyJson(resolved([], "running"), 202));
  const router = await chooseQuality();
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/add/quality"));
  expect(router.state.location.search).toBe("?id=res_v");
  expect(engine.resolves).toEqual([{ links: [LINK] }]);
  expect(engine.created).toHaveLength(0);
});

test("AC2 a link with one quality is added without the quality dialog", async () => {
  engine.resolutions.set("res_v", resolved([720]));
  engine.resolving(() => replyJson(resolved([], "running"), 202));
  const router = await chooseQuality();
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created).toHaveLength(1);
  expect(engine.created[0]?.body).toMatchObject({ url: "https://media.example.test/watch/bunny/720", media: { height: 720, container: "mp4" } });
});

test("a link with no quality still opens the quality dialog, which says so", async () => {
  engine.resolutions.set("res_v", resolved([]));
  engine.resolving(() => replyJson(resolved([], "running"), 202));
  const router = await chooseQuality();
  await waitFor(() => expect(router.state.location.search).toBe("?id=res_v"));
});

test("a resolution that fails shows its code and stays in the dialog", async () => {
  engine.resolutions.set("res_v", resolved([], "failed", { code: "extractor.denied", values: {} }));
  engine.resolving(() => replyJson(resolved([], "running"), 202));
  const router = await chooseQuality();
  expect(await screen.findByText("Không thêm được. Mã lỗi: extractor.denied")).toBeTruthy();
  expect(router.state.location.pathname).toBe("/downloads/add");
});

test("a resolution that cannot start shows its code", async () => {
  engine.resolving(() => replyProblem(422, "link.invalid"));
  await chooseQuality();
  expect(await screen.findByText("Không thêm được. Mã lỗi: link.invalid")).toBeTruthy();
});

test("a single quality that cannot be added shows the code of the add", async () => {
  engine.resolutions.set("res_v", resolved([720]));
  engine.resolving(() => replyJson(resolved([], "running"), 202));
  engine.creating(() => replyProblem(409, "download.conflict"));
  await chooseQuality();
  expect(await screen.findByText("Không thêm được. Mã lỗi: download.conflict")).toBeTruthy();
});

test("a resolution still running is read again until the engine has finished it", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout"] });
  engine.resolving(() => replyJson(resolved([], "running"), 202));
  engine.resolutions.set("res_v", resolved([], "running"));
  const { resolveLink } = await import("../views/add/quality-step.ts");
  const result = resolveLink(LINK);
  await vi.advanceTimersByTimeAsync(10);
  engine.resolutions.set("res_v", resolved([1080, 720]));
  await vi.advanceTimersByTimeAsync(1100);
  expect(await result).toMatchObject({ state: "done" });
});

test("a resolution that disappears while it is read fails with the code of the engine", async () => {
  engine.resolving(() => replyJson(resolved([], "running"), 202));
  const { resolveLink } = await import("../views/add/quality-step.ts");
  expect(await resolveLink(LINK)).toEqual({ state: "failed", code: "test.404" });
});

test("a failed resolution without a reason gets a general code", async () => {
  engine.resolving(() => replyJson(resolved([], "running"), 202));
  engine.resolutions.set("res_v", resolved([], "failed"));
  const { resolveLink } = await import("../views/add/quality-step.ts");
  expect(await resolveLink(LINK)).toEqual({ state: "failed", code: "resolution.failed" });
});

const SECRET = "top-secret-bearer-token";
const CURL_CMD = `curl 'https://example.test/archive.zip' -H 'Authorization: Bearer ${SECRET}'`;

test("AC1 a pasted cURL command is sent as curl without url and never shows or logs headers", async () => {
  const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
  const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
  const err = vi.spyOn(console, "error").mockImplementation(() => undefined);
  try {
    const user = userEvent.setup();
    const router = await opened("/downloads/add");
    await user.click(field());
    await user.paste(CURL_CMD);
    expect(screen.queryByText("Chưa phải link tải được")).toBeNull();
    expect(engine.probes).toHaveLength(0);
    expect(screen.getByRole("button", { name: "Tải ngay" })).toBeEnabled();
    await user.click(screen.getByRole("button", { name: "Tải ngay" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
    expect(engine.created).toHaveLength(1);
    expect(engine.created[0]?.body).toMatchObject({
      curl: CURL_CMD,
      desired_state: "running",
      target: { root: "r1", folder: "", name: null },
      plan: { queue: "q1", connections: null, priority: 0 },
    });
    expect(engine.created[0]?.body).not.toHaveProperty("url");
    expect(engine.created[0]?.body).not.toHaveProperty("draft");
    expect(log).not.toHaveBeenCalled();
    expect(warn).not.toHaveBeenCalled();
    expect(err).not.toHaveBeenCalled();
  } finally {
    log.mockRestore();
    warn.mockRestore();
    err.mockRestore();
  }
});

test("AC2 curl.needs_consent from the fake engine shows the refusal plainly and adds nothing", async () => {
  const user = userEvent.setup();
  const router = await opened("/downloads/add");
  const insecure = `curl -k 'https://example.test/file.bin' -H 'Authorization: Bearer ${SECRET}'`;
  engine.creating(() => replyProblem(422, "curl.needs_consent"));
  await user.click(field());
  await user.paste(insecure);
  await user.click(screen.getByRole("button", { name: "Tải ngay" }));
  expect(await screen.findByText("Cần xác nhận bỏ qua chứng chỉ TLS")).toBeTruthy();
  const alert = screen.getByRole("alert");
  expect(alert.textContent).toContain("-k hoặc --insecure");
  expect(alert.textContent).not.toContain(SECRET);
  expect(router.state.location.pathname).toBe("/downloads/add");
  expect(engine.created).toHaveLength(1);
  expect(engine.created[0]?.body).toMatchObject({ curl: insecure });
});

test("curl.invalid shows the unsupported option name from the problem detail without leaking headers", async () => {
  const user = userEvent.setup();
  const router = await opened("/downloads/add");
  const bad = `curl --ftp-ssl 'https://example.test/file.bin' -H 'Cookie: sid=${SECRET}'`;
  engine.creating(() => replyProblem(422, "curl.invalid", { option: "--ftp-ssl" }));
  await user.click(field());
  await user.paste(bad);
  await user.click(screen.getByRole("button", { name: "Tải ngay" }));
  expect(await screen.findByText("Lệnh cURL không hợp lệ")).toBeTruthy();
  const alert = screen.getByRole("alert");
  expect(alert.textContent).toContain("--ftp-ssl");
  expect(alert.textContent).not.toContain(SECRET);
  expect(router.state.location.pathname).toBe("/downloads/add");
});

test("curl.invalid without an option and curl.file_refused show their plain messages", async () => {
  const user = userEvent.setup();
  await opened("/downloads/add");
  engine.creating(() => replyProblem(422, "curl.invalid"));
  await user.click(field());
  await user.paste("curl 'https://example.test/unclosed");
  await user.click(screen.getByRole("button", { name: "Tải ngay" }));
  expect(await screen.findByText("Lệnh cURL không hợp lệ")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toContain("không phải lệnh cURL được hỗ trợ");
  engine.creating(() => replyProblem(422, "curl.file_refused"));
  await user.click(screen.getByRole("button", { name: "Tải ngay" }));
  expect(await screen.findByText("Từ chối tùy chọn đọc tệp của cURL")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toContain("đọc tệp trên máy");
});

test("a pasted cURL for a media link sends curl without breaking the quality step or leaking into navigation", async () => {
  const user = userEvent.setup();
  const router = await opened("/downloads/add");
  const mediaCurl = `curl.exe "https://media.example.test/watch/bunny" -H "Cookie: sid=${SECRET}"`;
  await user.click(field());
  await user.paste(mediaCurl);
  await new Promise((done) => setTimeout(done, WAIT_MS + 50));
  expect(engine.probes).toHaveLength(0);
  expect(engine.resolves).toHaveLength(0);
  await user.click(screen.getByRole("button", { name: "Thêm hàng loạt" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads/add/many"));
  expect(router.state.location.search).toBe("");
  await router.navigate("/downloads/add");
  await dialog();
  await user.click(field());
  await user.paste(mediaCurl);
  await user.click(screen.getByRole("button", { name: "Để tải sau" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created).toHaveLength(1);
  expect(engine.created[0]?.body).toMatchObject({ curl: mediaCurl, desired_state: "paused" });
  expect(engine.created[0]?.body).not.toHaveProperty("url");
});

test("AC2 accepting the insecure TLS warning resends with insecure_tls_consent true and adds the download", async () => {
  const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
  const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
  const err = vi.spyOn(console, "error").mockImplementation(() => undefined);
  try {
    const user = userEvent.setup();
    const router = await opened("/downloads/add");
    const insecure = `curl -k 'https://self-signed.test/archive.bin' -H 'Authorization: Bearer ${SECRET}'`;
    engine.creating((body) =>
      body.insecure_tls_consent === true
        ? replyJson(download("dl_tls", 1, { name: "archive.bin", insecure_tls_consent: true }), 201)
        : replyProblem(422, "curl.needs_consent"),
    );

    await user.click(field());
    await user.paste(insecure);
    await user.click(screen.getByRole("button", { name: "Tải ngay" }));

    expect(await screen.findByText("Cần xác nhận bỏ qua chứng chỉ TLS")).toBeTruthy();
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain("-k hoặc --insecure");
    expect(alert.textContent).not.toContain(SECRET);
    expect(engine.created).toHaveLength(1);
    expect(engine.created[0]?.body).not.toHaveProperty("insecure_tls_consent");

    await user.click(screen.getByRole("button", { name: "Cho phép riêng lượt tải này" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
    expect(engine.created).toHaveLength(2);
    expect(engine.created[1]?.body).toMatchObject({
      curl: insecure,
      insecure_tls_consent: true,
      desired_state: "running",
    });
    expect(engine.created[1]?.body).not.toHaveProperty("url");
    expect(log).not.toHaveBeenCalled();
    expect(warn).not.toHaveBeenCalled();
    expect(err).not.toHaveBeenCalled();
  } finally {
    log.mockRestore();
    warn.mockRestore();
    err.mockRestore();
  }
});

test("AC2 insecure TLS consent preserves Download later, cancel dismisses, and editing clears the warning", async () => {
  const user = userEvent.setup();
  const router = await opened("/downloads/add");
  const insecure = `curl --insecure 'https://self-signed.test/later.bin' -H 'Cookie: sid=${SECRET}'`;
  engine.creating((body) =>
    body.insecure_tls_consent === true
      ? replyJson(download("dl_later", 1, { name: "later.bin", insecure_tls_consent: true }), 201)
      : replyProblem(422, "curl.needs_consent"),
  );

  await user.click(field());
  await user.paste(insecure);
  await user.click(screen.getByRole("button", { name: "Để tải sau" }));
  expect(await screen.findByRole("button", { name: "Cho phép riêng lượt tải này" })).toBeTruthy();

  // Cancel dismisses the warning without sending a second request.
  await user.click(screen.getByRole("button", { name: "Hủy" }));
  expect(screen.queryByRole("button", { name: "Cho phép riêng lượt tải này" })).toBeNull();
  expect(engine.created).toHaveLength(1);

  // Trigger warning again, then edit the link: warning clears so consent cannot apply to another command.
  await user.click(screen.getByRole("button", { name: "Để tải sau" }));
  expect(await screen.findByRole("button", { name: "Cho phép riêng lượt tải này" })).toBeTruthy();
  await user.type(field(), " ");
  expect(screen.queryByRole("button", { name: "Cho phép riêng lượt tải này" })).toBeNull();

  // Trigger once more via Download later and accept: resends paused with insecure_tls_consent true.
  await user.click(screen.getByRole("button", { name: "Để tải sau" }));
  await user.click(await screen.findByRole("button", { name: "Cho phép riêng lượt tải này" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created.at(-1)?.body).toMatchObject({
    curl: insecure,
    insecure_tls_consent: true,
    desired_state: "paused",
  });
});
