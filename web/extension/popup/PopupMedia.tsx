import { useEffect, useState, type JSX } from "react";
import { call } from "../bridge/port.ts";
import { headersFor } from "../capture/context.ts";
import { captureKey } from "../capture/key.ts";
import { PAGE_QUERY, runMenu, type RunMenuTools } from "../capture/menus.ts";
import { isCapturePolicy, isEngineOffError, onSite, type CapturePolicy } from "../capture/policy.ts";
import { askEngineOrigin } from "../capture/relay.ts";
import { skipSitesAfterToggle } from "../entrypoints/popup/missed.ts";
import { TAB_MEDIA_QUERY } from "../media/tabs.ts";
import {
  hasMediaStreamsCapability,
  isAudioMedia,
  mediaMeta,
  mediaRowState,
  mergeTabMedia,
  videoQualityUrl,
  type PopupMediaItem,
} from "./media-model.ts";
import {
  CaptureSwitch,
  POLL_MS,
  activeTab,
  language,
  openEnginePath,
  readPolicy,
  useColorScheme,
  webSite,
  within,
  type Connection,
  type Language,
  type TabSummary,
} from "./shared.tsx";
import "../entrypoints/popup/popup.css";
import "./popup-media.css";

interface Copy {
  title: string;
  switchLabel: string;
  heading: (count: number) => string;
  emptyHeading: string;
  empty: string;
  download: string;
  imagesTitle: (count: number) => string;
  scrollHint: string;
  chooseImages: string;
  allLinks: string;
  allTabs: string;
  offline: string;
  openApp: string;
  saveFailed: string;
  stale: string;
  downloadFailed: string;
}

const WORDS: Record<Language, Copy> = {
  vi: {
    title: "xDownloader",
    switchLabel: "Bắt link trên trang này",
    heading: (n) => `${n} media trên trang này`,
    emptyHeading: "Media trên trang này",
    empty: "Không thấy media nào trên trang này",
    download: "Tải",
    imagesTitle: (n) => `${n} ảnh, gồm cả bộ sưu tập`,
    scrollHint: "Cuộn hết trang để thấy thêm",
    chooseImages: "Chọn ảnh",
    allLinks: "Mọi link trên trang",
    allTabs: "Từ mọi tab",
    offline: "Không thể kết nối tới app",
    openApp: "Mở app",
    saveFailed: "Không lưu được thay đổi",
    stale: "Cài đặt đã thay đổi. Hãy thử lại.",
    downloadFailed: "Không bắt đầu tải được",
  },
  en: {
    title: "xDownloader",
    switchLabel: "Capture on this website",
    heading: (n) => `${n} media ${n === 1 ? "file" : "files"} on this page`,
    emptyHeading: "Media on this page",
    empty: "No media found on this page",
    download: "Download",
    imagesTitle: (n) => `${n} ${n === 1 ? "image" : "images"}, albums included`,
    scrollHint: "Scrolls the page to find more",
    chooseImages: "Choose",
    allLinks: "All links here",
    allTabs: "From all tabs",
    offline: "Could not connect to the app",
    openApp: "Open app",
    saveFailed: "Could not save the change",
    stale: "Settings changed. Try again.",
    downloadFailed: "Could not start the download",
  },
};

function VideoGlyph(): JSX.Element {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <rect x="4" y="4" width="16" height="16" rx="2" />
      <path d="M8 4v16M16 4v16M4 8h4M4 16h4M4 12h16M16 8h4M16 16h4" />
    </svg>
  );
}

function AudioGlyph(): JSX.Element {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="6" cy="17" r="3" />
      <circle cx="16" cy="17" r="3" />
      <path d="M9 17V4h10v13M9 8h10" />
    </svg>
  );
}

function FileGlyph(): JSX.Element {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M14 3v4a1 1 0 0 0 1 1h4" />
      <path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
    </svg>
  );
}

function asMediaList(value: unknown): PopupMediaItem[] {
  const rows = (value as { media?: unknown } | null)?.media;
  return Array.isArray(rows) ? (rows as PopupMediaItem[]) : [];
}

async function readCapabilities(): Promise<boolean | null> {
  try {
    return hasMediaStreamsCapability(await within(call<unknown>("GET", "/capabilities")));
  } catch {
    return null;
  }
}

async function readTabMedia(tabId: number | undefined): Promise<PopupMediaItem[]> {
  if (tabId === undefined) return [];
  const [fromBg, fromDom] = await Promise.all([
    globalThis.chrome.runtime.sendMessage({ type: TAB_MEDIA_QUERY, tabId }).catch(() => undefined),
    globalThis.chrome.tabs.sendMessage(tabId, { type: PAGE_QUERY, what: "media" }).catch(() => undefined),
  ]);
  return mergeTabMedia(asMediaList(fromBg), asMediaList(fromDom));
}

async function readImageCount(tabId: number | undefined): Promise<number> {
  if (tabId === undefined) return 0;
  const answer = (await globalThis.chrome.tabs
    .sendMessage(tabId, { type: PAGE_QUERY, what: "images" })
    .catch(() => undefined)) as { images?: unknown } | undefined;
  return Array.isArray(answer?.images) ? answer.images.length : 0;
}

async function sendMediaDownload(item: PopupMediaItem, tab: TabSummary | undefined): Promise<void> {
  const pageUrl = tab?.url ?? "";
  const incognito = tab?.incognito === true;
  const headers = await headersFor({ url: item.url, finalUrl: item.url, referrer: pageUrl, incognito });
  if (item.kind === "file") {
    const key = await captureKey("GET", item.url, null);
    await within(call("POST", "/captures", {
      link: item.url,
      method: "GET",
      page: pageUrl,
      headers,
      size: item.size ?? null,
      name: item.title || null,
      private: incognito,
      force: true,
    }, [["Idempotency-Key", key]]));
    return;
  }
  const created = await within(call<{ id?: unknown }>("POST", "/resolutions", { links: [item.url], headers }));
  if (typeof created?.id !== "string") throw new Error("resolution.invalid");
  const origin = await askEngineOrigin((message) => globalThis.chrome.runtime.sendMessage(message));
  await globalThis.chrome.tabs.create({ url: videoQualityUrl(created.id, origin) });
}

function MediaAlert(p: {
  connection: Connection;
  actionError: string;
  offlineText: string;
  openAppText: string;
  onOpenApp(): void;
}): JSX.Element | null {
  if (p.connection === "offline") {
    return (
      <div className="popup-offline" role="alert">
        <span>{p.offlineText}</span>
        <button className="media-action" onClick={p.onOpenApp} type="button">{p.openAppText}</button>
      </div>
    );
  }
  return p.actionError === "" ? null : <p className="popup-alert" role="alert">{p.actionError}</p>;
}

function MediaRow(p: {
  item: PopupMediaItem;
  hasStreams: boolean | null;
  lang: Language;
  downloadLabel: string;
  disabled: boolean;
  onDownload(item: PopupMediaItem): void;
}): JSX.Element {
  const audio = isAudioMedia(p.item);
  const meta = mediaMeta(p.item, p.lang);
  const rowState = mediaRowState(p.item, p.hasStreams, p.lang);
  const streamPending = (p.item.kind === "hls" || p.item.kind === "dash") && p.hasStreams === null;
  return (
    <li className="media-row">
      <span aria-hidden="true" className="media-icon" data-kind={audio ? "audio" : "video"}>
        {audio ? <AudioGlyph /> : <VideoGlyph />}
      </span>
      <div className="media-copy">
        <span className="media-name" title={p.item.title}>{p.item.title}</span>
        <span className="media-meta num">{meta}</span>
        {rowState.kind === "note" ? <span className="media-note">{rowState.text}</span> : null}
      </div>
      {rowState.kind === "download" ? (
        <button
          aria-label={`${p.downloadLabel} ${p.item.title}`}
          className="media-action"
          disabled={p.disabled || streamPending}
          onClick={() => p.onDownload(p.item)}
          type="button"
        >
          {p.downloadLabel}
        </button>
      ) : null}
    </li>
  );
}

function ImagesRow(p: {
  count: number;
  label: string;
  hint: string;
  actionLabel: string;
  disabled: boolean;
  onChoose(): void;
}): JSX.Element | null {
  if (p.count <= 0) return null;
  return (
    <div className="media-row media-images-row">
      <span aria-hidden="true" className="media-icon" data-kind="images"><FileGlyph /></span>
      <div className="media-copy">
        <span className="media-name" title={p.label}>{p.label}</span>
        <span className="media-meta">{p.hint}</span>
      </div>
      <button className="media-action" disabled={p.disabled} onClick={p.onChoose} type="button">
        {p.actionLabel}
      </button>
    </div>
  );
}

function createCollectionTools(
  origin: string | undefined,
  onOffline: () => void,
  onNotice: (text: string) => void,
): RunMenuTools {
  return {
    has: (permission) => globalThis.chrome.permissions.contains({ permissions: [permission] }),
    request: (permission) => globalThis.chrome.permissions.request({ permissions: [permission] }),
    tabs: () => globalThis.chrome.tabs.query({}),
    askPage: (tabId, query) => globalThis.chrome.tabs.sendMessage(tabId, query),
    tell: async (_tabId, notice) => onNotice(notice),
    call: <T,>(method: string, path: string, body?: unknown): Promise<T> =>
      within(call<T>(method, path, body)).catch((error: unknown) => {
        if (isEngineOffError(error)) onOffline();
        throw error;
      }),
    headers: headersFor,
    open: (url) => {
      void globalThis.chrome.tabs.create({ url });
    },
    engineOrigin: () => origin,
  };
}

function isCapturingSite(policy: CapturePolicy | null, site: string): boolean {
  return policy !== null && site !== "" && !policy.skip_sites.some((entry) => onSite(site, entry));
}

/** V66: Media list in the extension popup. */
export function PopupMedia(): JSX.Element {
  const lang = language();
  const text = WORDS[lang];
  const [tab, setTab] = useState<TabSummary | undefined>(undefined);
  const [policy, setPolicy] = useState<CapturePolicy | null>(null);
  const [hasStreams, setHasStreams] = useState<boolean | null>(null);
  const [media, setMedia] = useState<PopupMediaItem[]>([]);
  const [imageCount, setImageCount] = useState(0);
  const [connection, setConnection] = useState<Connection>("loading");
  const [pending, setPending] = useState(false);
  const [actionError, setActionError] = useState("");
  useColorScheme();

  useEffect(() => {
    let mounted = true;
    let timer: number | undefined;

    async function refresh(): Promise<void> {
      const currentTab = await activeTab();
      const [nextPolicy, nextStreams, nextMedia, nextImages] = await Promise.all([
        readPolicy(),
        readCapabilities(),
        readTabMedia(currentTab?.id),
        readImageCount(currentTab?.id),
      ]);
      if (!mounted) return;
      setTab(currentTab);
      setMedia(nextMedia);
      setImageCount(nextImages);
      if (nextPolicy !== null) setPolicy(nextPolicy);
      if (nextStreams !== null) setHasStreams(nextStreams);
      setConnection(nextPolicy === null || nextStreams === null ? "offline" : "ready");
      setActionError("");
      timer = window.setTimeout(() => void refresh(), POLL_MS);
    }

    void refresh();
    return () => {
      mounted = false;
      window.clearTimeout(timer);
    };
  }, []);

  async function toggleSite(currentPolicy: CapturePolicy, currentSite: string): Promise<void> {
    setPending(true);
    setActionError("");
    try {
      const fields = { skip_sites: skipSitesAfterToggle(currentPolicy, currentSite) };
      const updated = await within(call<unknown>("PATCH", "/capture-policy", fields, [["If-Match", `"${String(currentPolicy.revision)}"`]]));
      if (!isCapturePolicy(updated)) throw new Error("capture.policy.invalid");
      setPolicy(updated);
    } catch (error) {
      if (isEngineOffError(error)) setConnection("offline");
      setActionError(error instanceof Error && error.message === "revision.old" ? text.stale : text.saveFailed);
    } finally {
      setPending(false);
    }
  }

  async function downloadItem(item: PopupMediaItem): Promise<void> {
    setPending(true);
    setActionError("");
    try {
      await sendMediaDownload(item, tab);
    } catch (error) {
      if (isEngineOffError(error)) setConnection("offline");
      setActionError(text.downloadFailed);
    } finally {
      setPending(false);
    }
  }

  async function runCollection(kind: "images" | "page" | "tabs"): Promise<void> {
    setPending(true);
    setActionError("");
    try {
      const origin = await askEngineOrigin((message) => globalThis.chrome.runtime.sendMessage(message));
      const tools = createCollectionTools(origin, () => setConnection("offline"), setActionError);
      await runMenu(kind, { pageUrl: tab?.url }, tab ?? {}, tools);
    } finally {
      setPending(false);
    }
  }

  async function openApp(): Promise<void> {
    setActionError("");
    if (!(await openEnginePath("/"))) {
      setConnection("offline");
      setActionError(text.offline);
    }
  }

  const site = webSite(tab?.url ?? "");
  const capturingSite = isCapturingSite(policy, site);
  const engineLocked = connection !== "ready" || pending;
  const heading = media.length > 0 ? text.heading(media.length) : text.emptyHeading;

  return (
    <main className="popup-media" lang={lang}>
      <header className="popup-header">
        <h1>{text.title}</h1>
        <CaptureSwitch
          checked={capturingSite}
          disabled={engineLocked || site === ""}
          label={text.switchLabel}
          language={lang}
          onToggle={() => void toggleSite(policy!, site)}
        />
      </header>
      <MediaAlert
        actionError={actionError}
        connection={connection}
        offlineText={text.offline}
        onOpenApp={() => void openApp()}
        openAppText={text.openApp}
      />
      <section aria-labelledby="media-title" className="media-section">
        <h2 id="media-title">{heading}</h2>
        {media.length === 0 ? (
          <p className="media-empty">{text.empty}</p>
        ) : (
          <ul aria-label={heading} className="media-list">
            {media.map((item) => (
              <MediaRow
                disabled={engineLocked}
                downloadLabel={text.download}
                hasStreams={hasStreams}
                item={item}
                key={item.url}
                lang={lang}
                onDownload={(entry) => void downloadItem(entry)}
              />
            ))}
          </ul>
        )}
        <ImagesRow
          actionLabel={text.chooseImages}
          count={imageCount}
          disabled={engineLocked || site === ""}
          hint={text.scrollHint}
          label={text.imagesTitle(imageCount)}
          onChoose={() => void runCollection("images")}
        />
      </section>
      <footer className="media-foot">
        <button className="media-foot-btn" disabled={engineLocked || site === ""} onClick={() => void runCollection("page")} type="button">
          {text.allLinks}
        </button>
        <button className="media-foot-btn" disabled={engineLocked} onClick={() => void runCollection("tabs")} type="button">
          {text.allTabs}
        </button>
      </footer>
    </main>
  );
}
