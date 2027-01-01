// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { forgetSettings } from "../data/engine-settings.ts";
import { LanguageProvider, type Language } from "@xdownloader/design/i18n";
import type { Resolution } from "../data/resolutions.ts";
import { store } from "../data/store.ts";
import { replyProblem, startEngine, stubRequest } from "../data/testkit.ts";
import { VideoQuality } from "../views/add/VideoQuality.tsx";
import { Providers } from "./providers.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

const ITEMS = [
  { name: "Big Buck Bunny 2160p", height: 2160, codec: "vp9", fps: 60, size: 1_900_000_000 },
  { name: "Big Buck Bunny 1080p", height: 1080, codec: "h264", fps: 60, size: 642_000_000 },
  { name: "Big Buck Bunny 720p", height: 720, codec: "h264", fps: 30, size: 318_000_000 },
  { name: "Big Buck Bunny 480p", height: 480, codec: "h264", fps: 30, size: 164_000_000 },
] as const;

function resolution(overrides: Partial<Resolution> = {}): Resolution {
  return {
    id: "res_video",
    state: "done",
    title: "Big Buck Bunny",
    page_url: "https://media.example.test/watch/bunny",
    items: ITEMS.map((item) => ({
      ...item,
      link: `https://media.example.test/watch/bunny/${item.height}`,
      kind: "media",
      version: null,
      platform: null,
      fits: true,
      checksum: false,
      language: null,
      seconds: 596,
      author: "Blender Foundation",
      audio: ["en", "vi"],
      subtitles: ["vi", "en"],
      index: null,
      reason: null,
      released_at: null,
      prerelease: false,
      memory_bytes: null,
    })),
    failure: null,
    ...overrides,
  };
}

let engine: ReturnType<typeof startEngine>;

beforeEach(() => {
  forgetSettings();
  engine = startEngine();
  engine.resolutions.set("res_video", resolution());
  engine.setModule("media", { last: null });
  store.setConnection("open");
});

afterEach(() => {
  cleanup();
  forgetSettings();
  store.setConnection("open");
  vi.unstubAllGlobals();
});

function open(id = "res_video", language: Language = "vi") {
  const router = createMemoryRouter([
    { path: "/downloads", element: <p>downloads</p> },
    { path: "/downloads/add/quality", element: <VideoQuality /> },
  ], { initialEntries: [`/downloads/add/quality?id=${id}`] });
  render(<Providers><LanguageProvider language={language}><RouterProvider router={router} /></LanguageProvider></Providers>);
  return router;
}

async function ready() {
  open();
  await screen.findByRole("dialog", { name: "Chọn chất lượng video" });
  await screen.findByRole("radio", { name: /1080p/ });
}

test("AC1 the dialog presents media choices, audio estimate, and all V26 settings", async () => {
  await ready();
  expect(screen.getByText("Big Buck Bunny")).toBeTruthy();
  expect(screen.getByText("09:56 · Blender Foundation")).toBeTruthy();
  expect(screen.getByRole("radio", { name: /2160p 60fps/ })).toBeTruthy();
  expect(screen.getByRole("radio", { name: /1080p 60fps/ })).toHaveAttribute("aria-checked", "true");
  expect(screen.getByRole("checkbox", { name: /Chỉ lấy âm thanh.*khoảng 14 MB/ })).toBeTruthy();
  expect(screen.getByRole("combobox", { name: "Tiếng" })).toBeTruthy();
  expect(screen.getByRole("combobox", { name: "Phụ đề" })).toHaveValue("Tiếng Việt");
  await userEvent.setup().click(screen.getByRole("button", { name: "Tùy chọn khác" }));
  expect(screen.getByRole("combobox", { name: "Định dạng" })).toHaveValue("MP4");
  expect(screen.getByRole("textbox", { name: "Chỉ lấy đoạn" })).toBeTruthy();
  expect(screen.getByRole("checkbox", { name: "Gắn ảnh bìa và chương" })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: "Bỏ đoạn quảng cáo" })).toBeTruthy();
  expect(screen.getByRole("checkbox", { name: "Tải cả danh sách phát" })).toBeTruthy();
});

test("AC2 remembers the chosen resolution and Vietnamese subtitles for the next video", async () => {
  const user = userEvent.setup();
  engine.setModule("media", { last: {
    height: 1080,
    codec: "h264",
    audio_only: false,
    audio_language: "en",
    subtitle_language: "en",
    container: "mp4",
    from: null,
    to: null,
    cover: true,
    skip_sponsors: false,
    whole_playlist: false,
  } });
  engine.resolutions.set("res_video_next", resolution({ id: "res_video_next", title: "Next video" }));
  const router = open();
  await screen.findByRole("radio", { name: /1080p/ });
  expect(screen.getByRole("combobox", { name: "Phụ đề" })).toHaveValue("English");
  await user.click(screen.getByRole("combobox", { name: "Phụ đề" }));
  const vietnameseOption = screen.getAllByText("Tiếng Việt", { exact: true }).at(-1);
  expect(vietnameseOption).toBeDefined();
  await user.click(vietnameseOption as HTMLElement);
  await user.click(screen.getByRole("radio", { name: /2160p/ }));
  await user.click(screen.getByRole("radio", { name: /1080p/ }));
  await user.click(screen.getByRole("button", { name: "Tải video" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.settingPatches[0]?.body.last).toMatchObject({ height: 1080, subtitle_language: "vi" });
  await router.navigate("/downloads/add/quality?id=res_video_next");
  await screen.findByText("Next video");
  expect(screen.getByRole("radio", { name: /1080p 60fps/ })).toHaveAttribute("aria-checked", "true");
  expect(screen.getByRole("combobox", { name: "Phụ đề" })).toHaveValue("Tiếng Việt");
});

test("the selected media and options are sent as MediaWant and the last choice is saved", async () => {
  const user = userEvent.setup();
  const router = open();
  await screen.findByRole("radio", { name: /1080p/ });
  await user.click(screen.getByRole("radio", { name: /2160p/ }));
  await user.click(screen.getByRole("button", { name: "Tùy chọn khác" }));
  await user.click(screen.getByRole("combobox", { name: "Định dạng" }));
  await user.click(await screen.findByText("MKV", { exact: true }));
  await user.type(screen.getByRole("textbox", { name: "Chỉ lấy đoạn" }), "00:10 - 01:20");
  await user.click(screen.getByRole("checkbox", { name: "Bỏ đoạn quảng cáo" }));
  await user.click(screen.getByRole("checkbox", { name: "Tải cả danh sách phát" }));
  await user.click(screen.getByRole("button", { name: "Tải video" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created).toHaveLength(1);
  expect(engine.created[0]?.body).toEqual({
    url: "https://media.example.test/watch/bunny/2160",
    media: {
      height: 2160,
      codec: "vp9",
      audio_only: false,
      audio_language: "en",
      subtitle_language: "vi",
      container: "mkv",
      from: 10,
      to: 80,
      cover: true,
      skip_sponsors: true,
      whole_playlist: true,
    },
  });
  expect(engine.settingPatches).toEqual([{ id: "media", ifMatch: '"1"', body: { last: expect.objectContaining({ height: 2160, subtitle_language: "vi" }) }, status: 200 }]);
});

test("audio only sends a null height and codec with an estimated size", async () => {
  const user = userEvent.setup();
  const router = open();
  await screen.findByRole("checkbox", { name: /Chỉ lấy âm thanh/ });
  await user.click(screen.getByRole("checkbox", { name: /Chỉ lấy âm thanh/ }));
  await user.click(screen.getByRole("button", { name: "Tải nhạc" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created[0]?.body).toMatchObject({
    media: { height: null, codec: null, audio_only: true, audio_language: "en", subtitle_language: "vi" },
  });
});

test("AC3 losing the engine shows the connection message, disables actions and keeps inputs", async () => {
  const user = userEvent.setup();
  await ready();
  await user.click(screen.getByRole("button", { name: "Tùy chọn khác" }));
  const segment = screen.getByRole("textbox", { name: "Chỉ lấy đoạn" });
  await user.type(segment, "00:10 - 01:20");
  act(() => store.setConnection("engine_stopped"));
  expect(await screen.findByText("Mất kết nối")).toBeTruthy();
  expect(segment).toHaveValue("00:10 - 01:20");
  expect(segment).toBeDisabled();
  expect(screen.getByRole("radio", { name: /1080p/ })).toBeDisabled();
  expect(screen.getByRole("checkbox", { name: /Chỉ lấy âm thanh/ })).toBeDisabled();
  expect(screen.getByRole("combobox", { name: "Tiếng" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Tải video" })).toBeDisabled();
});

test("AC4 every action is keyboard reachable in order and axe reports zero WCAG 2.2 AA faults", async () => {
  const user = userEvent.setup();
  await ready();
  const controls = [
    screen.getByRole("button", { name: "Đóng" }),
    screen.getByRole("radio", { name: /2160p/ }),
    screen.getByRole("radio", { name: /1080p/ }),
    screen.getByRole("radio", { name: /720p/ }),
    screen.getByRole("radio", { name: /480p/ }),
    screen.getByRole("checkbox", { name: /Chỉ lấy âm thanh/ }),
    screen.getByRole("combobox", { name: "Tiếng" }),
    screen.getByRole("combobox", { name: "Phụ đề" }),
    screen.getByRole("button", { name: "Tùy chọn khác" }),
  ];
  expect(controls[0]).toHaveFocus();
  for (const [index, control] of controls.slice(1).entries()) {
    await user.tab();
    expect(control).toHaveFocus();
    if (index === 0) {
      await user.keyboard("{Enter}");
      expect(control).toHaveAttribute("aria-checked", "true");
    }
    if (index === 5) {
      await user.keyboard("{Enter}");
      await user.keyboard("{Escape}");
    }
  }
  await user.keyboard("{Enter}");
  const expanded = [
    screen.getByRole("combobox", { name: "Định dạng" }),
    screen.getByRole("textbox", { name: "Chỉ lấy đoạn" }),
    screen.getByRole("checkbox", { name: "Gắn ảnh bìa và chương" }),
    screen.getByRole("checkbox", { name: "Bỏ đoạn quảng cáo" }),
    screen.getByRole("checkbox", { name: "Tải cả danh sách phát" }),
    screen.getByRole("button", { name: "Tải video" }),
  ];
  for (const [index, control] of expanded.entries()) {
    await user.tab();
    expect(control).toHaveFocus();
    if (index === 0) {
      await user.keyboard("{Enter}");
      await user.keyboard("{Escape}");
    }
  }
  const result = await axe.run(document.body, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] } });
  expect(result.violations).toEqual([]);
  await user.keyboard("{Enter}");
  expect(await screen.findByText("downloads")).toBeTruthy();
});

test("a missing resolution shows its error and leaves the download action disabled", async () => {
  const router = createMemoryRouter([{ path: "/downloads/add/quality", element: <VideoQuality /> }], { initialEntries: ["/downloads/add/quality"] });
  render(<Providers><RouterProvider router={router} /></Providers>);
  expect(await screen.findByText("resolution.missing")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải video" })).toBeDisabled();
});

test("download errors stay in the dialog with the user's choices intact", async () => {
  const user = userEvent.setup();
  engine.creating(() => replyProblem(422, "link.invalid"));
  open();
  await screen.findByRole("radio", { name: /1080p/ });
  await user.click(screen.getByRole("button", { name: "Tùy chọn khác" }));
  const segment = screen.getByRole("textbox", { name: "Chỉ lấy đoạn" });
  await user.type(segment, "00:10 - 01:20");
  await user.click(screen.getByRole("button", { name: "Tải video" }));
  expect(await screen.findByText(/link.invalid/)).toBeTruthy();
  expect(segment).toHaveValue("00:10 - 01:20");
});

test("audio and cover options can be cleared, invalid segments explain the required format", async () => {
  const user = userEvent.setup();
  open();
  await screen.findByRole("radio", { name: /1080p/ });
  await user.click(screen.getByRole("combobox", { name: "Tiếng" }));
  await user.click((await screen.findAllByText("Tự chọn", { exact: true })).at(-1) as HTMLElement);
  expect(screen.getByRole("combobox", { name: "Tiếng" })).toHaveValue("Tự chọn");
  await user.click(screen.getByRole("button", { name: "Tùy chọn khác" }));
  await user.click(screen.getByRole("combobox", { name: "Định dạng" }));
  await user.click(await screen.findByText("MKV", { exact: true }));
  await user.click(screen.getByRole("combobox", { name: "Định dạng" }));
  await user.click(await screen.findByText("MP4", { exact: true }));
  await user.click(screen.getByRole("checkbox", { name: "Gắn ảnh bìa và chương" }));
  const segment = screen.getByRole("textbox", { name: "Chỉ lấy đoạn" });
  await user.type(segment, "bad");
  expect(screen.getByText("Nhập thời gian bắt đầu và kết thúc theo dạng phút:giây")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải video" })).toBeDisabled();
  await user.clear(segment);
  expect(screen.getByRole("button", { name: "Tải video" })).toBeEnabled();
});

test("empty media results and resolution state messages keep download unavailable", async () => {
  engine.resolutions.set("res_empty", resolution({ id: "res_empty", items: [] }));
  engine.resolutions.set("res_running", resolution({ id: "res_running", state: "running" }));
  engine.resolutions.set("res_failed", resolution({ id: "res_failed", state: "failed", failure: { code: "extractor.denied", values: {} } }));
  engine.resolutions.set("res_failed_unknown", resolution({ id: "res_failed_unknown", state: "failed", failure: null }));

  open("res_empty");
  expect(await screen.findByText("Không tìm thấy chất lượng video nào")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tải video" })).toBeDisabled();

  cleanup();
  open("res_running", "en");
  expect(await screen.findByText("Loading video details…")).toBeTruthy();
  cleanup();
  open("res_failed", "en");
  expect(await screen.findByText("extractor.denied")).toBeTruthy();
  cleanup();
  open("res_failed_unknown");
  expect(await screen.findByText("resolution.failed")).toBeTruthy();
});

test("English copy and the dialog close action work", async () => {
  const user = userEvent.setup();
  const router = open("res_video", "en");
  await screen.findByRole("radio", { name: /1080p/ });
  expect(screen.getByRole("dialog", { name: "Choose video quality" })).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Close" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
});

test("unknown language tags remain selectable and equal-height codecs have distinct choices", async () => {
  const user = userEvent.setup();
  const base = resolution().items[1]!;
  engine.resolutions.set("res_codec", resolution({ id: "res_codec", items: [
    { ...base, codec: "av1", link: "https://media.example.test/av1", audio: ["fr"], subtitles: ["fr"] },
    { ...base, name: "Adaptive audio", height: null, codec: null, fps: null, size: null, link: "https://media.example.test/audio" },
    base,
  ] }));
  open("res_codec");
  await screen.findByRole("radio", { name: /1080p 60fps AV1/ });
  expect(screen.getByRole("combobox", { name: "Tiếng" })).toHaveValue("fr");
  await user.click(screen.getByRole("radio", { name: /1080p 60fps H.264/ }));
  expect(screen.getByRole("radio", { name: /1080p 60fps H.264/ })).toHaveAttribute("aria-checked", "true");
});

test("audio-only add failures show an audio-specific message", async () => {
  const user = userEvent.setup();
  engine.creating(() => replyProblem(422, "link.invalid"));
  open();
  await screen.findByRole("radio", { name: /1080p/ });
  await user.click(screen.getByRole("checkbox", { name: /Chỉ lấy âm thanh/ }));
  await user.click(screen.getByRole("button", { name: "Tải nhạc" }));
  expect(await screen.findByText("Không tải được âm thanh. Mã lỗi: link.invalid")).toBeTruthy();
});

test("downloads can proceed when the media settings endpoint is unavailable", async () => {
  const user = userEvent.setup();
  forgetSettings();
  engine = startEngine();
  engine.resolutions.set("res_video", resolution());
  const router = open();
  await screen.findByRole("radio", { name: /1080p/ });
  await user.click(screen.getByRole("button", { name: "Tải video" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/downloads"));
  expect(engine.created).toHaveLength(1);
  expect(engine.settingPatches).toHaveLength(0);
});
