// @vitest-environment happy-dom
import { act } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import axe from "axe-core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_POLICY, type CapturePolicy } from "../capture/policy.ts";
import {
  PLAYER_DOWNLOAD_COMMAND,
  PLAYER_HIDE_COMMAND,
  PLAYER_OPEN_APP_COMMAND,
  PLAYER_STATE_QUERY,
} from "../media/player.ts";
import type { Media } from "../media/detect.ts";
import { PlayerButton, startPlayerButtons } from "./player-button.content.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AXE_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

const SAMPLE_VIDEO: Media = {
  kind: "file",
  url: "https://download.blender.org/peach/bigbuckbunny_movies/BigBuckBunny_320x180.mp4",
  title: "Big Buck Bunny",
  height: 1080,
  size: 64_657_027,
  protected: false,
};

let online: boolean;
let policy: CapturePolicy;
let hasStreams: boolean | null;
let tabMedia: Media[];
let lang: string;
let downloadAnswer: { ok: boolean; offline?: boolean; code?: string };
let hideAnswer: { ok: boolean; offline?: boolean; code?: string; policy?: CapturePolicy };
let openAppAnswer: { ok: boolean };
let sendMessage: ReturnType<typeof vi.fn>;

function installChrome(): void {
  sendMessage = vi.fn(async (message: { type?: string; site?: string }) => {
    if (message.type === PLAYER_STATE_QUERY) {
      return {
        online,
        hidden: policy.hidden_button_sites.includes("download.blender.org"),
        policy,
        hasStreams,
        media: tabMedia,
      };
    }
    if (message.type === PLAYER_DOWNLOAD_COMMAND) return downloadAnswer;
    if (message.type === PLAYER_HIDE_COMMAND) {
      if (hideAnswer.ok) {
        policy = { ...policy, hidden_button_sites: [...policy.hidden_button_sites, "download.blender.org"], revision: policy.revision + 1 };
        return { ok: true, policy };
      }
      return hideAnswer;
    }
    if (message.type === PLAYER_OPEN_APP_COMMAND) return openAppAnswer;
    return {};
  });
  Object.defineProperty(window, "chrome", {
    configurable: true,
    value: {
      runtime: { sendMessage },
      i18n: { getUILanguage: () => lang },
    },
  });
}

beforeEach(() => {
  online = true;
  policy = { ...DEFAULT_POLICY, hidden_button_sites: [], revision: 2 };
  hasStreams = true;
  tabMedia = [SAMPLE_VIDEO];
  lang = "vi";
  downloadAnswer = { ok: true };
  hideAnswer = { ok: true };
  openAppAnswer = { ok: true };
  installChrome();
});

afterEach(() => {
  vi.useRealTimers();
  cleanup();
  document.body.innerHTML = "";
  document.querySelectorAll("[data-xdl-player-host]").forEach((el) => el.remove());
});

describe("V67 PlayerButton component", () => {
  it("AC1 renders 'Tải video này' and 'Ẩn trên trang này' in Vietnamese and English", async () => {
    render(<PlayerButton />);
    expect(await screen.findByRole("button", { name: "Tải video này" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Ẩn trên trang này" })).toBeInTheDocument();

    cleanup();
    lang = "en";
    render(<PlayerButton />);
    expect(await screen.findByRole("button", { name: "Download this video" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Hide on this website" })).toBeInTheDocument();
  });

  it("triggers shared media download routing on click and hides site on X click", async () => {
    render(<PlayerButton />);
    const download = await screen.findByRole("button", { name: "Tải video này" });
    fireEvent.click(download);
    await waitFor(() => {
      expect(sendMessage).toHaveBeenCalledWith({
        type: PLAYER_DOWNLOAD_COMMAND,
        media: SAMPLE_VIDEO,
      });
    });

    const hide = screen.getByRole("button", { name: "Ẩn trên trang này" });
    fireEvent.click(hide);
    await waitFor(() => {
      expect(sendMessage).toHaveBeenCalledWith({ type: PLAYER_HIDE_COMMAND, site: expect.any(String) });
    });
    expect(screen.queryByRole("button", { name: "Tải video này" })).not.toBeInTheDocument();
  });

  it("AC3 shows offline alert after 5 seconds, disables engine controls, and keeps Mở app active", async () => {
    vi.useFakeTimers();
    render(<PlayerButton />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByRole("button", { name: "Tải video này" })).toBeEnabled();

    online = false;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
      await Promise.resolve();
    });

    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    expect(screen.getByRole("button", { name: "Tải video này" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Ẩn trên trang này" })).toBeDisabled();
    const openApp = screen.getByRole("button", { name: "Mở app" });
    expect(openApp).toBeEnabled();
    fireEvent.click(openApp);
    await act(async () => {
      await Promise.resolve();
    });
    expect(sendMessage).toHaveBeenCalledWith({ type: PLAYER_OPEN_APP_COMMAND });
  });

  it("shows DRM and unsupported stream notes via shared mediaRowState without a download button", async () => {
    tabMedia = [{ ...SAMPLE_VIDEO, protected: true }];
    render(<PlayerButton />);
    expect(await screen.findByText("Video có bảo vệ, không tải được")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Tải video này" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Ẩn trên trang này" })).toBeEnabled();

    cleanup();
    tabMedia = [{ kind: "hls", url: "https://download.blender.org/stream.m3u8", title: "Stream", protected: false }];
    hasStreams = false;
    render(<PlayerButton />);
    expect(await screen.findByText("Chưa hỗ trợ loại video này")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Tải video này" })).not.toBeInTheDocument();
  });

  it("AC4 has reading-order controls and 0 axe WCAG 2.2 AA violations", async () => {
    const { container } = render(<PlayerButton />);
    const download = await screen.findByRole("button", { name: "Tải video này" });
    const hide = screen.getByRole("button", { name: "Ẩn trên trang này" });
    const buttons = [...container.querySelectorAll("button")];
    expect(buttons).toEqual([download, hide]);

    const result = await axe.run(container, { runOnly: { type: "tag", values: AXE_TAGS } });
    expect(result.violations).toEqual([]);
  });
});

describe("V67 content script closed shadow root attachment", () => {
  it("mounts in a closed shadow root at the upper left of a video, shown on pause/hover and hidden while playing", async () => {
    const video = document.createElement("video");
    video.src = SAMPLE_VIDEO.url;
    let paused = true;
    Object.defineProperty(video, "paused", { configurable: true, get: () => paused });
    vi.spyOn(video, "getBoundingClientRect").mockReturnValue({
      top: 100,
      left: 80,
      right: 720,
      bottom: 460,
      width: 640,
      height: 360,
      x: 80,
      y: 100,
      toJSON: () => ({}),
    });
    document.body.append(video);

    let controller!: ReturnType<typeof startPlayerButtons>;
    await act(async () => {
      controller = startPlayerButtons(
        {
          language: "vi",
          scheme: "light",
          href: "https://download.blender.org/demo/",
          sendMessage,
        },
        document,
        window,
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    const host = document.querySelector<HTMLElement>("[data-xdl-player-host]");
    expect(host).not.toBeNull();
    // Closed shadow root: page scripts cannot access shadowRoot!
    expect(host?.shadowRoot).toBeNull();
    expect(host?.style.top).toBe("112px");
    expect(host?.style.left).toBe("92px");

    const shadow = controller.shadows()[0];
    expect(shadow?.textContent).toContain("Tải video này");

    // Playing with mouse away hides the overlay
    paused = false;
    await act(async () => {
      video.dispatchEvent(new Event("play"));
    });
    expect(shadow?.querySelector(".on-player")).toBeNull();

    // Hovering the video shows it again
    await act(async () => {
      video.dispatchEvent(new MouseEvent("mouseenter"));
    });
    expect(shadow?.querySelector(".on-player")).not.toBeNull();

    // Mouse leaving hides it again while playing
    await act(async () => {
      video.dispatchEvent(new MouseEvent("mouseleave"));
    });
    expect(shadow?.querySelector(".on-player")).toBeNull();

    // Pausing shows it again
    paused = true;
    await act(async () => {
      video.dispatchEvent(new Event("pause"));
    });
    expect(shadow?.querySelector(".on-player")).not.toBeNull();

    await act(async () => {
      controller.stop();
    });
    expect(document.querySelector("[data-xdl-player-host]")).toBeNull();
  });

  it("handles runtime/action errors, stream pending, unmount races, overlay hover/focus, and X teardown", async () => {
    // Missing chrome.runtime.sendMessage -> offline (returns empty when no media yet)
    Object.defineProperty(window, "chrome", { configurable: true, value: {} });
    const missing = render(<PlayerButton />);
    await act(async () => {
      await Promise.resolve();
    });
    expect(missing.container.innerHTML).toBe("");
    missing.unmount();

    // Malformed state replies (null, bad types, bad media) and unmount during pending call
    let resolvePending!: (value: unknown) => void;
    const deferred = vi.fn(() => new Promise((resolve) => { resolvePending = resolve; }));
    const unmountWhileResolving = render(<PlayerButton sendMessage={deferred} />);
    unmountWhileResolving.unmount();
    resolvePending({ online: true, hidden: false, policy, hasStreams: true, media: [SAMPLE_VIDEO] });

    let rejectPending!: (reason?: unknown) => void;
    const deferredReject = vi.fn(() => new Promise((_resolve, reject) => { rejectPending = reject; }));
    const unmountWhileRejecting = render(<PlayerButton sendMessage={deferredReject} />);
    unmountWhileRejecting.unmount();
    rejectPending(new Error("boom"));
    await act(async () => {
      await Promise.resolve();
    });

    // Malformed state replies set offline
    installChrome();
    for (const badReply of [null, { online: "yes", hidden: false, media: [] }, { online: true, hidden: false, media: "bad" }]) {
      const badView = render(
        <PlayerButton
          sendMessage={vi.fn(async () => badReply)}
          video={{ src: SAMPLE_VIDEO.url }}
        />,
      );
      expect(await badView.findByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
      badView.unmount();
    }

    // Stream pending (hls/dash with hasStreams === null) disables download button
    const streamPendingView = render(
      <PlayerButton
        sendMessage={vi.fn(async () => ({
          online: true,
          hidden: false,
          policy,
          hasStreams: null,
          media: [{ kind: "dash", url: "https://download.blender.org/m.mpd", title: "m.mpd", protected: false }],
        }))}
      />,
    );
    const pendingBtn = await streamPendingView.findByRole("button", { name: "Tải video này" });
    expect(pendingBtn).toBeDisabled();
    streamPendingView.unmount();

    // Download failures: ok=false online, ok=false offline, thrown error
    installChrome();
    downloadAnswer = { ok: false, offline: false, code: "capture.refused" };
    render(<PlayerButton />);
    fireEvent.click(await screen.findByRole("button", { name: "Tải video này" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không bắt đầu tải được");

    downloadAnswer = { ok: false, offline: true, code: "engine.not_started" };
    fireEvent.click(screen.getByRole("button", { name: "Tải video này" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    cleanup();

    // Download throws -> offline
    const throwDownload = vi.fn(async (msg: { type?: string }) => {
      if (msg.type === PLAYER_STATE_QUERY) return { online: true, hidden: false, policy, hasStreams: true, media: [SAMPLE_VIDEO] };
      throw new Error("boom");
    });
    render(<PlayerButton sendMessage={throwDownload} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tải video này" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    cleanup();

    // Hide failures: revision.old -> stale, generic failure, offline failure, thrown error, null reply
    installChrome();
    hideAnswer = { ok: false, offline: false, code: "revision.old" };
    render(<PlayerButton />);
    fireEvent.click(await screen.findByRole("button", { name: "Ẩn trên trang này" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Cài đặt đã thay đổi. Hãy thử lại.");

    hideAnswer = { ok: false, offline: false, code: "setting.invalid" };
    fireEvent.click(screen.getByRole("button", { name: "Ẩn trên trang này" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không lưu được thay đổi");

    hideAnswer = { ok: false, offline: true, code: "engine.not_started" };
    fireEvent.click(screen.getByRole("button", { name: "Ẩn trên trang này" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    cleanup();

    const throwHide = vi.fn(async (msg: { type?: string }) => {
      if (msg.type === PLAYER_STATE_QUERY) return { online: true, hidden: false, policy, hasStreams: true, media: [SAMPLE_VIDEO] };
      if (msg.type === PLAYER_HIDE_COMMAND) throw new Error("boom");
      if (msg.type === PLAYER_OPEN_APP_COMMAND) return null;
      return { ok: true };
    });
    render(<PlayerButton sendMessage={throwHide} />);
    fireEvent.click(await screen.findByRole("button", { name: "Ẩn trên trang này" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    // Open app returning null (ok=false) keeps offline alert
    fireEvent.click(screen.getByRole("button", { name: "Mở app" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    cleanup();

    // Open app throwing keeps offline alert
    const throwOpen = vi.fn(async (msg: { type?: string }) => {
      if (msg.type === PLAYER_STATE_QUERY) return { online: false, hidden: false, policy, hasStreams: true, media: [SAMPLE_VIDEO] };
      throw new Error("open failed");
    });
    render(<PlayerButton sendMessage={throwOpen} />);
    fireEvent.click(await screen.findByRole("button", { name: "Mở app" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    cleanup();

    // Content script: tiny video ignored, <source> element described, overlay hover/focus, resize update, shrink removal, X teardown
    hideAnswer = { ok: true };
    installChrome();
    const tiny = document.createElement("video");
    vi.spyOn(tiny, "getBoundingClientRect").mockReturnValue({
      top: 0, left: 0, right: 10, bottom: 10, width: 10, height: 10, x: 0, y: 0, toJSON: () => ({}),
    });
    const video = document.createElement("video");
    const source = document.createElement("source");
    source.setAttribute("src", SAMPLE_VIDEO.url);
    source.setAttribute("type", "video/mp4");
    const emptySource = document.createElement("source");
    video.append(emptySource, source);
    let rect = { top: 20, left: 20, right: 660, bottom: 380, width: 640, height: 360, x: 20, y: 20, toJSON: () => ({}) };
    vi.spyOn(video, "getBoundingClientRect").mockImplementation(() => rect);
    let paused = false;
    Object.defineProperty(video, "paused", { configurable: true, get: () => paused });
    document.body.append(tiny, video);

    let controller!: ReturnType<typeof startPlayerButtons>;
    await act(async () => {
      controller = startPlayerButtons(
        { language: "vi", scheme: "light", href: "https://download.blender.org/demo/", sendMessage },
        document,
        window,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(controller.shadows()).toHaveLength(1);
    const shadow = controller.shadows()[0]!;
    const mount = shadow.querySelector("div")!;

    // Overlay hover and focus keep button shown while playing
    await act(async () => {
      mount.dispatchEvent(new MouseEvent("mouseenter"));
    });
    expect(shadow.querySelector(".on-player")).not.toBeNull();
    await act(async () => {
      mount.dispatchEvent(new MouseEvent("mouseleave"));
      mount.dispatchEvent(new FocusEvent("focusin"));
    });
    expect(shadow.querySelector(".on-player")).not.toBeNull();
    await act(async () => {
      mount.dispatchEvent(new FocusEvent("focusout"));
    });
    expect(shadow.querySelector(".on-player")).toBeNull();

    // Window resize updates existing overlay; shrinking below min size hides and removes it
    paused = true;
    await act(async () => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(shadow.querySelector(".on-player")).not.toBeNull();

    // Clicking X triggers hidePage -> tears down host and ignores later resize
    const hideBtn = shadow.querySelector<HTMLButtonElement>(".player-hide")!;
    await act(async () => {
      hideBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(controller.shadows()).toHaveLength(0);
    await act(async () => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(controller.shadows()).toHaveLength(0);

    // Start a second controller and shrink the video to cover placeHost false + removal
    hideAnswer = { ok: true };
    policy = { ...DEFAULT_POLICY, hidden_button_sites: [], revision: 2 };
    let c2!: ReturnType<typeof startPlayerButtons>;
    await act(async () => {
      c2 = startPlayerButtons(
        { language: "vi", scheme: "light", href: "https://download.blender.org/demo/", sendMessage },
        document,
        window,
      );
      await Promise.resolve();
    });
    expect(c2.shadows()).toHaveLength(1);
    rect = { top: 0, left: 0, right: 20, bottom: 20, width: 20, height: 20, x: 0, y: 0, toJSON: () => ({}) };
    await act(async () => {
      video.dispatchEvent(new Event("pause"));
      window.dispatchEvent(new Event("resize"));
    });
    expect(c2.shadows()).toHaveLength(0);
    c2.stop();
  });
});
