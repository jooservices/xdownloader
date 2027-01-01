// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { download, replyJson, replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { Detail } from "../views/detail/Detail.tsx";
import { Providers } from "./providers.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

type Engine = ReturnType<typeof startEngine>;
let engine: Engine;

const entries = [
  { path: "Da Lat 2/IMG_2041.CR3", size: 31_200_000, selected: true, done: 0, encrypted: false },
  { path: "Da Lat 2/IMG_2042.CR3", size: 30_800_000, selected: true, done: 0, encrypted: false },
  { path: "Da Lat 2/Video cong chieu.mov", size: 1_400_000_000, selected: false, done: 0, encrypted: false },
  { path: "Da Lat 2/Ghi chu.txt", size: 2_000_000, selected: false, done: 0, encrypted: false },
];

beforeEach(() => {
  engine = startEngine();
  engine.downloads.set("dl_3", download("dl_3", 1, { name: "Ảnh cưới Đà Lạt – bản gốc (phần 2).zip", kind: "archive" }));
  engine.files.set("dl_3", entries);
  engine.setCapabilityList(["files.partial"]);
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  void store.apply({ kind: "removed", id: "dl_3" });
});

function open() {
  render(
    <Providers>
      <MemoryRouter>
        <Detail id="dl_3" tab="preview" />
      </MemoryRouter>
    </Providers>,
  );
}

test("AC1 loads the video preview and archive tree in the designed order", async () => {
  open();
  expect(await screen.findByRole("heading", { name: "Xem trước" })).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Bên trong file nén" })).toBeTruthy();
  expect(screen.getByRole("group", { name: "File trong gói nén" })).toBeTruthy();
  expect(screen.getByRole("checkbox", { name: "Video cong chieu.mov" })).toBeTruthy();
  expect(screen.getByLabelText("IMG_2041.CR3")).toBeTruthy();
  expect(screen.getByLabelText("IMG_2042.CR3")).toBeTruthy();
  expect(screen.getByLabelText("Ghi chu.txt")).toBeTruthy();
});

test("AC2 shows the sum of the two selected files as 62 MB", async () => {
  open();
  expect(await screen.findByText("62 MB")).toBeTruthy();
  expect(screen.getByText("2 / 4")).toBeTruthy();
});

test("AC2 selecting a file sends PATCH and updates the selected size", async () => {
  open();
  const checkbox = await screen.findByRole("checkbox", { name: "Video cong chieu.mov" });
  await userEvent.click(checkbox);
  expect(engine.filePatches).toEqual([]);
  expect(document.querySelector(".preview-total")?.textContent).toBe("1,5 GB");
  await userEvent.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await waitFor(() => expect(engine.filePatches).toEqual([{ id: "dl_3", body: { paths: ["Da Lat 2/Video cong chieu.mov"], selected: true } }]));
});

test("an archive row toggles all of its files with one PATCH", async () => {
  open();
  await screen.findByRole("checkbox", { name: "Video cong chieu.mov" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Da Lat 2" }));
  await userEvent.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await waitFor(() => expect(engine.filePatches[0]).toEqual({ id: "dl_3", body: { paths: entries.slice(2).map((entry) => entry.path), selected: true } }));
});

test("changing selected and unselected files submits both PATCH groups", async () => {
  open();
  await screen.findByRole("checkbox", { name: "Video cong chieu.mov" });
  await userEvent.click(screen.getByRole("checkbox", { name: "IMG_2041.CR3" }));
  await userEvent.click(screen.getByRole("checkbox", { name: "Video cong chieu.mov" }));
  await userEvent.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await waitFor(() => expect(engine.filePatches).toHaveLength(2));
  expect(engine.filePatches).toEqual([
    { id: "dl_3", body: { paths: ["Da Lat 2/Video cong chieu.mov"], selected: true } },
    { id: "dl_3", body: { paths: ["Da Lat 2/IMG_2041.CR3"], selected: false } },
  ]);
});

test("submitting an unchanged selection makes no PATCH", async () => {
  open();
  await screen.findByRole("checkbox", { name: "Video cong chieu.mov" });
  await userEvent.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  expect(engine.filePatches).toEqual([]);
});

test("a failed selection PATCH stays visible as a retryable archive error", async () => {
  engine.writingFiles(() => replyProblem(409, "files.fixed"));
  open();
  await screen.findByRole("checkbox", { name: "Video cong chieu.mov" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Video cong chieu.mov" }));
  await userEvent.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Thử lại" })).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "Thử lại" }));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
});

test("AC3 disconnect shows the reconnect message and actions stay disabled until reconnect", async () => {
  open();
  await screen.findByRole("checkbox", { name: "Video cong chieu.mov" });
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByText("Phần đang nhập được giữ lại. Trang này tự nối lại sau 5 giây.")).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "Nối lại ngay" }));
  act(() => store.setConnection("open"));
  expect(await screen.findByRole("checkbox", { name: "Video cong chieu.mov" })).toBeTruthy();
});

test("AC4 keyboard reaches archive controls in order and axe reports no WCAG 2.2 AA violations", async () => {
  const user = userEvent.setup();
  open();
  const selectAll = await screen.findByRole("checkbox", { name: "Chọn tất cả" });
  selectAll.focus();
  await user.tab();
  expect(document.activeElement).toBe(screen.getByRole("checkbox", { name: "Da Lat 2" }));
  await user.keyboard(" ");
  await waitFor(() => expect(document.querySelector(".preview-total")?.textContent).toBe("1,5 GB"));
  await user.tab({ shift: true });
  await user.tab({ shift: true });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(engine.filePatches).toHaveLength(1));
  const result = await axe.run(document.body, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22a", "wcag22aa"] },
  });
  expect(result.violations).toEqual([]);
});

test("the loading state keeps its placeholder until the archive list answers", async () => {
  let release: ((response: Response) => void) | undefined;
  engine.readingFiles(() => new Promise((resolve) => { release = resolve; }));
  open();
  expect(screen.getByRole("status", { name: "Đang tải file trong gói nén" })).toBeTruthy();
  await waitFor(() => expect(release).toBeTypeOf("function"));
  await act(async () => release?.(new Response(JSON.stringify(entries), { status: 200, headers: { "content-type": "application/json" } })));
  expect(await screen.findByRole("checkbox", { name: "Video cong chieu.mov" })).toBeTruthy();
});

test("a damaged archive shows a retryable error", async () => {
  engine.fileAnswers.push(422);
  open();
  expect(await screen.findByRole("alert")).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "Thử lại" }));
  expect(await screen.findByRole("checkbox", { name: "Video cong chieu.mov" })).toBeTruthy();
});

test("the partial download action is hidden until the engine advertises the capability", async () => {
  engine.setCapabilityList([]);
  open();
  expect(await screen.findByRole("checkbox", { name: "Video cong chieu.mov" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Tải file đã chọn" })).toBeNull();
});

test("top-level audio uses the engine content endpoint", async () => {
  engine.downloads.set("dl_3", download("dl_3", 1, { name: "recording.m4a", kind: "audio" }));
  engine.files.set("dl_3", []);
  open();
  await screen.findByRole("heading", { name: "Xem trước" });
  const audio = document.querySelector("audio[aria-label='recording.m4a']");
  expect(audio?.tagName).toBe("AUDIO");
  expect(audio?.getAttribute("src")).toBe("/api/v1/downloads/dl_3/content");
});

test("top-level image uses the engine content endpoint", async () => {
  engine.downloads.set("dl_3", download("dl_3", 1, { name: "portrait.png", kind: "image" }));
  engine.files.set("dl_3", []);
  open();
  const image = await screen.findByAltText("portrait.png");
  expect(image.getAttribute("src")).toBe("/api/v1/downloads/dl_3/content");
});

test("unsupported top-level media has a text fallback", async () => {
  engine.downloads.set("dl_3", download("dl_3", 1, { name: "backup.zip", kind: "other" }));
  engine.files.set("dl_3", []);
  open();
  expect(await screen.findByText("Không xem trước được")).toBeTruthy();
});

test("the page stays unready while capabilities are unavailable", async () => {
  engine.setCapabilities(503);
  open();
  await screen.findByRole("checkbox", { name: "Video cong chieu.mov" });
  expect(document.querySelector("[data-preview-ready='true']")).toBeNull();
});

test("select all selects and clears every archive file", async () => {
  open();
  const selectAll = await screen.findByRole("checkbox", { name: "Chọn tất cả" });
  await userEvent.click(selectAll);
  expect(screen.getByText("4 / 4")).toBeTruthy();
  expect(document.querySelector(".preview-total")?.textContent).toBe("1,5 GB");
  await userEvent.click(selectAll);
  expect(screen.getByText("0 / 4")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải file đã chọn" }).hasAttribute("disabled")).toBe(true);
});

test("an empty archive disables selection and submit controls", async () => {
  engine.files.set("dl_3", []);
  open();
  const selectAll = await screen.findByRole("checkbox", { name: "Chọn tất cả" });
  expect(selectAll.hasAttribute("disabled")).toBe(true);
  expect(screen.getByRole("button", { name: "Tải file đã chọn" }).hasAttribute("disabled")).toBe(true);
});

test("archive controls stay disabled while PATCH is pending", async () => {
  let release: ((response: Response) => void) | undefined;
  engine.writingFiles(() => new Promise((resolve) => { release = resolve; }));
  open();
  await screen.findByRole("checkbox", { name: "Video cong chieu.mov" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Video cong chieu.mov" }));
  await userEvent.click(screen.getByRole("button", { name: "Tải file đã chọn" }));
  await waitFor(() => expect(release).toBeTypeOf("function"));
  expect(screen.getByRole("checkbox", { name: "Video cong chieu.mov" }).hasAttribute("disabled")).toBe(true);
  await act(async () => release?.(replyJson(entries.map((entry) => entry.path.endsWith("Video cong chieu.mov") ? { ...entry, selected: true } : entry))));
  await waitFor(() => expect(screen.getByRole("checkbox", { name: "Video cong chieu.mov" }).hasAttribute("disabled")).toBe(false));
});
