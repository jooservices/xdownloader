import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MediaPlayer } from "./MediaPlayer.tsx";

const proto = HTMLMediaElement.prototype;
const play = vi.fn(() => Promise.resolve());
const pause = vi.fn();
const load = vi.fn();

beforeEach(() => {
  vi.useFakeTimers();
  Object.assign(proto, { play, pause, load });
});

afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
});

function media(container: HTMLElement): HTMLMediaElement {
  const el = container.querySelector("video, audio");
  if (!el) throw new Error("no media element");
  return el as HTMLMediaElement;
}

function set(el: HTMLMediaElement, values: Record<string, unknown>) {
  for (const [key, value] of Object.entries(values)) {
    Object.defineProperty(el, key, { value, configurable: true, writable: true });
  }
}

function open(ready: [number, number][], extra: Record<string, unknown> = {}) {
  const view = render(<MediaPlayer src="/c" ready={ready} kind="video" {...extra} />);
  const el = media(view.container);
  set(el, { duration: 100, currentTime: 0 });
  fireEvent(el, new Event("loadedmetadata"));
  return { ...view, el };
}

describe("MediaPlayer", () => {
  it("uses the content route as the source of video and sound", () => {
    const v = render(<MediaPlayer src="/downloads/1/content" ready={[]} kind="video" />);
    expect(media(v.container).tagName).toBe("VIDEO");
    expect(media(v.container).getAttribute("src")).toBe("/downloads/1/content");
    v.unmount();
    const a = render(<MediaPlayer src="/x" ready={[]} kind="audio" />);
    expect(media(a.container).tagName).toBe("AUDIO");
  });

  it("marks the part that exists in seconds of the length", () => {
    const { container } = open([[0, 40], [98, 100]]);
    const marks = container.querySelectorAll(".media-ready span");
    expect(marks).toHaveLength(2);
    expect((marks[0] as HTMLElement).style.left).toBe("0%");
    expect((marks[0] as HTMLElement).style.width).toBe("40%");
    expect((marks[1] as HTMLElement).style.left).toBe("98%");
  });

  it("marks nothing while the length is unknown", () => {
    const { container, el } = open([[0, 40]]);
    set(el, { duration: Number.NaN });
    fireEvent(el, new Event("durationchange"));
    expect(container.querySelector(".media-ready")).toBeNull();
  });

  it("plays the part that exists", () => {
    const { el } = open([[0, 40]]);
    set(el, { currentTime: 20 });
    fireEvent(el, new Event("timeupdate"));
    expect(pause).not.toHaveBeenCalled();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("pauses and waits at the end of the data", () => {
    const { el } = open([[0, 40], [98, 100]]);
    set(el, { currentTime: 39.9 });
    fireEvent(el, new Event("timeupdate"));
    expect(pause).toHaveBeenCalled();
    expect(screen.getByRole("status").textContent).toBe("đang chờ dữ liệu");
  });

  it("does not wait at the end of the whole file", () => {
    const { el } = open([[0, 100]]);
    set(el, { currentTime: 99.9 });
    fireEvent(el, new Event("timeupdate"));
    expect(pause).not.toHaveBeenCalled();
  });

  it("does not wait for a time outside the ready parts", () => {
    const { el } = open([[0, 40]]);
    set(el, { currentTime: 70 });
    fireEvent(el, new Event("timeupdate"));
    expect(pause).not.toHaveBeenCalled();
  });

  it("waits when the element has no data", () => {
    const { el } = open([[0, 40]]);
    fireEvent(el, new Event("waiting"));
    expect(screen.getByRole("status")).toBeTruthy();
  });

  it("tries again every second while running and goes on when the data is there", () => {
    const view = open([[0, 40], [98, 100]]);
    set(view.el, { currentTime: 40 });
    fireEvent(view.el, new Event("waiting"));
    act(() => vi.advanceTimersByTime(1000));
    expect(load).toHaveBeenCalledTimes(1);
    act(() => vi.advanceTimersByTime(1000));
    expect(load).toHaveBeenCalledTimes(2);
    expect(play).not.toHaveBeenCalled();
    view.rerender(<MediaPlayer src="/c" ready={[[0, 60]]} kind="video" />);
    act(() => vi.advanceTimersByTime(1000));
    expect(load).toHaveBeenCalledTimes(2);
    expect(play).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("tries again when the place is in no ready part", () => {
    const { el } = open([[0, 40]]);
    set(el, { currentTime: 70 });
    fireEvent(el, new Event("waiting"));
    act(() => vi.advanceTimersByTime(1000));
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("goes back to the place after a new load", () => {
    const { el } = open([[0, 40]]);
    set(el, { currentTime: 40 });
    fireEvent(el, new Event("waiting"));
    act(() => vi.advanceTimersByTime(1000));
    set(el, { currentTime: 0 });
    fireEvent(el, new Event("loadedmetadata"));
    expect(el.currentTime).toBe(40);
    fireEvent(el, new Event("loadedmetadata"));
    expect(el.currentTime).toBe(40);
  });

  it("does not try again while the download is not running", () => {
    const { el } = open([[0, 40]], { running: false });
    set(el, { currentTime: 40 });
    fireEvent(el, new Event("waiting"));
    act(() => vi.advanceTimersByTime(3000));
    expect(load).not.toHaveBeenCalled();
    expect(screen.getByRole("status")).toBeTruthy();
  });

  it("stops trying when it is removed", () => {
    const { el, unmount } = open([[0, 40]]);
    fireEvent(el, new Event("waiting"));
    unmount();
    act(() => vi.advanceTimersByTime(3000));
    expect(load).not.toHaveBeenCalled();
  });

  it("waits when the network fails at the end of the data", () => {
    const { el } = open([[0, 40]]);
    set(el, { error: { code: 2 } });
    fireEvent(el, new Event("error"));
    expect(screen.getByRole("status")).toBeTruthy();
    expect(screen.queryByText("Mở bằng app khác")).toBeNull();
  });

  it("says so and offers to open the file for a format it cannot play", () => {
    const onOpen = vi.fn();
    const { el } = open([], { onOpen });
    set(el, { error: { code: 4 } });
    fireEvent(el, new Event("error"));
    expect(screen.getByRole("alert").textContent).toContain("không phát được");
    fireEvent.click(screen.getByRole("button", { name: "Mở bằng app khác" }));
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("uses the label it is given and hides the button without an action", () => {
    const view = open([], { onOpen: vi.fn(), openLabel: "Tải về máy này" });
    set(view.el, { error: { code: 3 } });
    fireEvent(view.el, new Event("error"));
    expect(screen.getByRole("button", { name: "Tải về máy này" })).toBeTruthy();
    view.unmount();
    const other = open([]);
    set(other.el, { error: { code: 3 } });
    fireEvent(other.el, new Event("error"));
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("uses the texts it is given", () => {
    const { el } = open([[0, 40]], { waitingText: "w", unsupportedText: "u" });
    fireEvent(el, new Event("waiting"));
    expect(screen.getByRole("status").textContent).toBe("w");
    set(el, { error: { code: 4 } });
    fireEvent(el, new Event("error"));
    expect(screen.getByRole("alert").textContent).toContain("u");
  });

  it("ignores an error without a code", () => {
    const { el } = open([[0, 40]]);
    set(el, { error: null });
    fireEvent(el, new Event("error"));
    expect(screen.queryByRole("alert")).toBeNull();
  });
});
