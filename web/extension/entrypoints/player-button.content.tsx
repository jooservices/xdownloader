import { useEffect, useState, type JSX } from "react";
import { createRoot, type Root } from "react-dom/client";
import tokens from "@xdownloader/design/tokens.css?raw";
import type { Scheme } from "../capture/notice.ts";
import type { Media } from "../media/detect.ts";
import {
  PLAYER_DOWNLOAD_COMMAND,
  PLAYER_HIDE_COMMAND,
  PLAYER_OPEN_APP_COMMAND,
  PLAYER_STATE_QUERY,
  pickVideoMedia,
  type PlayerActionReply,
  type PlayerStateReply,
  type VideoElementDescriptor,
} from "../media/player.ts";
import { mediaRowState, type PopupMediaItem } from "../popup/media-model.ts";
import { POLL_MS, language, within, type Connection, type Language } from "../popup/shared.tsx";
import { shadowCss } from "./caught.content.tsx";
import playerButtonCss from "./player-button.css?raw";

export type RuntimeSender = (message: unknown) => Promise<unknown>;

export interface PlayerButtonProps {
  lang?: Language;
  site?: string;
  video?: VideoElementDescriptor;
  visible?: boolean;
  sendMessage?: RuntimeSender;
  onHidden?: () => void;
}

export interface PlayerEnv {
  language: Language;
  scheme: Scheme;
  href: string;
  sendMessage: RuntimeSender;
}

export interface PlayerController {
  shadows(): ShadowRoot[];
  stop(): void;
}

interface Copy {
  download: string;
  hide: string;
  offline: string;
  openApp: string;
  downloadFailed: string;
  saveFailed: string;
  stale: string;
}

const WORDS: Record<Language, Copy> = {
  vi: {
    download: "Tải video này",
    hide: "Ẩn trên trang này",
    offline: "Không thể kết nối tới app",
    openApp: "Mở app",
    downloadFailed: "Không bắt đầu tải được",
    saveFailed: "Không lưu được thay đổi",
    stale: "Cài đặt đã thay đổi. Hãy thử lại.",
  },
  en: {
    download: "Download this video",
    hide: "Hide on this website",
    offline: "Could not connect to the app",
    openApp: "Open app",
    downloadFailed: "Could not start the download",
    saveFailed: "Could not save the change",
    stale: "Settings changed. Try again.",
  },
};

const INSET_PX = 12;
const MIN_VIDEO_WIDTH = 80;
const MIN_VIDEO_HEIGHT = 60;

const BASE_HOST_STYLE = [
  "all:initial",
  "position:fixed",
  "z-index:2147483647",
  "display:block",
  "box-sizing:border-box",
  "pointer-events:none",
].join(";");

function DownloadGlyph(): JSX.Element {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" />
      <path d="M7 11l5 5l5-5" />
      <path d="M12 4v12" />
    </svg>
  );
}

function CloseGlyph(): JSX.Element {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M18 6L6 18" />
      <path d="M6 6l12 12" />
    </svg>
  );
}

function defaultSend(message: unknown): Promise<unknown> {
  const send = globalThis.chrome?.runtime?.sendMessage;
  if (typeof send !== "function") return Promise.reject(new Error("runtime.missing"));
  return send(message);
}

function asStateReply(value: unknown): PlayerStateReply | null {
  if (typeof value !== "object" || value === null) return null;
  const row = value as Partial<PlayerStateReply>;
  if (typeof row.online !== "boolean" || typeof row.hidden !== "boolean") return null;
  if (!Array.isArray(row.media)) return null;
  return row as PlayerStateReply;
}

function asActionReply(value: unknown): PlayerActionReply {
  if (typeof value !== "object" || value === null) return { ok: false };
  const row = value as Partial<PlayerActionReply>;
  return {
    ok: row.ok === true,
    ...(typeof row.offline === "boolean" ? { offline: row.offline } : {}),
    ...(typeof row.code === "string" ? { code: row.code } : {}),
  };
}

function resolveTarget(video: VideoElementDescriptor | undefined, media: Media[]): PopupMediaItem | null {
  if (video !== undefined) return pickVideoMedia(video, media);
  return media[0] ?? null;
}

function PlayerStatus(p: {
  connection: Connection;
  actionError: string;
  text: Copy;
  onOpenApp(): void;
}): JSX.Element | null {
  if (p.connection === "offline") {
    return (
      <div className="player-offline" role="alert">
        <span>{p.text.offline}</span>
        <button className="player-open-app" onClick={p.onOpenApp} type="button">
          {p.text.openApp}
        </button>
      </div>
    );
  }
  return p.actionError === "" ? null : (
    <p className="player-error" role="alert">
      {p.actionError}
    </p>
  );
}

function PrimaryAction(p: {
  target: PopupMediaItem;
  hasStreams: boolean | null;
  lang: Language;
  label: string;
  disabled: boolean;
  onDownload(): void;
}): JSX.Element {
  const rowState = mediaRowState(p.target, p.hasStreams, p.lang);
  if (rowState.kind === "note") {
    return (
      <span className="player-note" role="status">
        {rowState.text}
      </span>
    );
  }
  const streamPending = (p.target.kind === "hls" || p.target.kind === "dash") && p.hasStreams === null;
  return (
    <button
      className="player-download"
      disabled={p.disabled || streamPending}
      onClick={p.onDownload}
      type="button"
    >
      <DownloadGlyph />
      <span>{p.label}</span>
    </button>
  );
}

interface PlayerState {
  media: Media[];
  hasStreams: boolean | null;
  hidden: boolean;
  connection: Connection;
  actionError: string;
  setHidden(value: boolean): void;
  setConnection(value: Connection): void;
  setActionError(value: string): void;
}

function usePlayerState(send: RuntimeSender, site: string): PlayerState {
  const [media, setMedia] = useState<Media[]>([]);
  const [hasStreams, setHasStreams] = useState<boolean | null>(null);
  const [hidden, setHidden] = useState(false);
  const [connection, setConnection] = useState<Connection>("loading");
  const [actionError, setActionError] = useState("");

  useEffect(() => {
    let mounted = true;
    let timer: number | undefined;

    async function refresh(): Promise<void> {
      try {
        const reply = asStateReply(await within(send({ type: PLAYER_STATE_QUERY, href: site })));
        if (!mounted) return;
        if (reply === null) {
          setConnection("offline");
        } else {
          setMedia(reply.media);
          setHidden(reply.hidden);
          if (reply.hasStreams !== null) setHasStreams(reply.hasStreams);
          setConnection(reply.online ? "ready" : "offline");
          setActionError("");
        }
      } catch {
        if (!mounted) return;
        setConnection("offline");
      }
      timer = window.setTimeout(() => void refresh(), POLL_MS);
    }

    void refresh();
    return () => {
      mounted = false;
      window.clearTimeout(timer);
    };
  }, [send, site]);

  return { media, hasStreams, hidden, connection, actionError, setHidden, setConnection, setActionError };
}

function shouldRenderOverlay(hidden: boolean, visible: boolean, connection: Connection): boolean {
  if (hidden) return false;
  return visible || connection === "offline";
}

/** V67: Download button overlay placed at the upper left of a web video player. */
export function PlayerButton(props: PlayerButtonProps = {}): JSX.Element {
  const lang = props.lang ?? language();
  const text = WORDS[lang];
  const send = props.sendMessage ?? defaultSend;
  const site = props.site ?? window.location.href;
  const visible = props.visible ?? true;

  const state = usePlayerState(send, site);
  const [pending, setPending] = useState(false);

  const target = resolveTarget(props.video, state.media);
  if (target === null || !shouldRenderOverlay(state.hidden, visible, state.connection)) return <></>;

  async function onDownload(): Promise<void> {
    setPending(true);
    state.setActionError("");
    try {
      const reply = asActionReply(await within(send({ type: PLAYER_DOWNLOAD_COMMAND, media: target })));
      if (!reply.ok) {
        if (reply.offline) state.setConnection("offline");
        state.setActionError(text.downloadFailed);
      }
    } catch {
      state.setConnection("offline");
      state.setActionError(text.downloadFailed);
    } finally {
      setPending(false);
    }
  }

  async function onHide(): Promise<void> {
    setPending(true);
    state.setActionError("");
    try {
      const reply = asActionReply(await within(send({ type: PLAYER_HIDE_COMMAND, site })));
      if (reply.ok) {
        state.setHidden(true);
        props.onHidden?.();
      } else {
        if (reply.offline) state.setConnection("offline");
        state.setActionError(reply.code === "revision.old" ? text.stale : text.saveFailed);
      }
    } catch {
      state.setConnection("offline");
      state.setActionError(text.saveFailed);
    } finally {
      setPending(false);
    }
  }

  async function onOpenApp(): Promise<void> {
    state.setActionError("");
    try {
      const reply = asActionReply(await within(send({ type: PLAYER_OPEN_APP_COMMAND })));
      if (!reply.ok) {
        state.setConnection("offline");
        state.setActionError(text.offline);
      }
    } catch {
      state.setConnection("offline");
      state.setActionError(text.offline);
    }
  }

  const locked = state.connection !== "ready" || pending;

  return (
    <div className="on-player" lang={lang}>
      <div className="player-controls">
        <PrimaryAction
          disabled={locked}
          hasStreams={state.hasStreams}
          label={text.download}
          lang={lang}
          onDownload={() => void onDownload()}
          target={target}
        />
        <button
          aria-label={text.hide}
          className="player-hide"
          disabled={locked}
          onClick={() => void onHide()}
          title={text.hide}
          type="button"
        >
          <CloseGlyph />
        </button>
      </div>
      <PlayerStatus
        actionError={state.actionError}
        connection={state.connection}
        onOpenApp={() => void onOpenApp()}
        text={text}
      />
    </div>
  );
}

function describeVideo(video: HTMLVideoElement): VideoElementDescriptor {
  const sources = [...video.querySelectorAll("source")].map((source) => ({
    src: source.src || (source.getAttribute("src") ?? ""),
    type: source.type || (source.getAttribute("type") ?? ""),
  }));
  return {
    src: video.src || (video.getAttribute("src") ?? ""),
    currentSrc: video.currentSrc,
    videoHeight: video.videoHeight,
    sources,
  };
}

function isUsableVideo(video: HTMLVideoElement): boolean {
  const rect = video.getBoundingClientRect();
  return rect.width >= MIN_VIDEO_WIDTH && rect.height >= MIN_VIDEO_HEIGHT;
}

function placeHost(host: HTMLElement, video: HTMLVideoElement): boolean {
  const rect = video.getBoundingClientRect();
  if (rect.width < MIN_VIDEO_WIDTH || rect.height < MIN_VIDEO_HEIGHT) return false;
  host.style.top = `${String(Math.max(0, Math.round(rect.top + INSET_PX)))}px`;
  host.style.left = `${String(Math.max(0, Math.round(rect.left + INSET_PX)))}px`;
  return true;
}

interface AttachedVideo {
  shadow: ShadowRoot;
  update(): void;
  destroy(): void;
}

function attachToVideo(
  video: HTMLVideoElement,
  env: PlayerEnv,
  doc: Document,
  onHidden: () => void,
): AttachedVideo {
  const host = doc.createElement("div");
  host.setAttribute("data-xdl-player-host", "");
  host.lang = env.language;
  host.setAttribute("data-mantine-color-scheme", env.scheme);
  host.style.cssText = BASE_HOST_STYLE;

  const shadow = host.attachShadow({ mode: "closed" });
  const style = doc.createElement("style");
  style.textContent = shadowCss(tokens, playerButtonCss);
  const mount = doc.createElement("div");
  shadow.append(style, mount);
  doc.documentElement.append(host);

  const root: Root = createRoot(mount);
  let videoHovered = false;
  let overlayHovered = false;
  let focused = false;

  const renderOverlay = (): void => {
    const shown = placeHost(host, video) && (videoHovered || overlayHovered || video.paused || focused);
    root.render(
      <PlayerButton
        lang={env.language}
        onHidden={onHidden}
        sendMessage={env.sendMessage}
        site={env.href}
        video={describeVideo(video)}
        visible={shown}
      />,
    );
  };

  const onVideoEnter = (): void => {
    videoHovered = true;
    renderOverlay();
  };
  const onVideoLeave = (): void => {
    videoHovered = false;
    renderOverlay();
  };
  const onOverlayEnter = (): void => {
    overlayHovered = true;
    renderOverlay();
  };
  const onOverlayLeave = (): void => {
    overlayHovered = false;
    renderOverlay();
  };
  const onFocusIn = (): void => {
    focused = true;
    renderOverlay();
  };
  const onFocusOut = (): void => {
    focused = false;
    renderOverlay();
  };

  video.addEventListener("mouseenter", onVideoEnter);
  video.addEventListener("mouseleave", onVideoLeave);
  video.addEventListener("play", renderOverlay);
  video.addEventListener("pause", renderOverlay);
  video.addEventListener("ended", renderOverlay);
  video.addEventListener("loadedmetadata", renderOverlay);
  mount.addEventListener("mouseenter", onOverlayEnter);
  mount.addEventListener("mouseleave", onOverlayLeave);
  mount.addEventListener("focusin", onFocusIn);
  mount.addEventListener("focusout", onFocusOut);

  renderOverlay();

  return {
    shadow,
    update: renderOverlay,
    destroy(): void {
      video.removeEventListener("mouseenter", onVideoEnter);
      video.removeEventListener("mouseleave", onVideoLeave);
      video.removeEventListener("play", renderOverlay);
      video.removeEventListener("pause", renderOverlay);
      video.removeEventListener("ended", renderOverlay);
      video.removeEventListener("loadedmetadata", renderOverlay);
      mount.removeEventListener("mouseenter", onOverlayEnter);
      mount.removeEventListener("mouseleave", onOverlayLeave);
      mount.removeEventListener("focusin", onFocusIn);
      mount.removeEventListener("focusout", onFocusOut);
      root.unmount();
      host.remove();
    },
  };
}

/**
 * Watches `<video>` elements on a web page and attaches a closed shadow-root player button
 * at the upper-left corner of each video. Nothing is exposed to the host page.
 */
export function startPlayerButtons(env: PlayerEnv, doc: Document, win: Window): PlayerController {
  const attached = new Map<HTMLVideoElement, AttachedVideo>();
  let stopped = false;

  function teardownAll(): void {
    for (const entry of attached.values()) entry.destroy();
    attached.clear();
  }

  function hidePage(): void {
    stopped = true;
    teardownAll();
  }

  function syncVideos(): void {
    if (stopped) return;
    const current = new Set<HTMLVideoElement>();
    for (const video of doc.querySelectorAll("video")) {
      if (!isUsableVideo(video)) continue;
      current.add(video);
      const existing = attached.get(video);
      if (existing === undefined) {
        attached.set(video, attachToVideo(video, env, doc, hidePage));
      } else {
        existing.update();
      }
    }
    for (const [video, entry] of attached) {
      if (!current.has(video)) {
        entry.destroy();
        attached.delete(video);
      }
    }
  }

  const observer = new MutationObserver(syncVideos);
  observer.observe(doc.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ["src"] });
  win.addEventListener("scroll", syncVideos, true);
  win.addEventListener("resize", syncVideos);
  syncVideos();

  return {
    shadows: () => [...attached.values()].map((entry) => entry.shadow),
    stop(): void {
      stopped = true;
      observer.disconnect();
      win.removeEventListener("scroll", syncVideos, true);
      win.removeEventListener("resize", syncVideos);
      teardownAll();
    },
  };
}
