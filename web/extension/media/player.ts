import { ENGINE_ORIGIN, quoteRevision } from "../capture/notice.ts";
import {
  hiddenButtonSite,
  isCapturePolicy,
  isEngineOffError,
  onSite,
  siteOf,
  type CapturePolicy,
} from "../capture/policy.ts";
import { hasMediaStreamsCapability, isAudioMedia, type PopupMediaItem } from "../popup/media-model.ts";
import { classify, type Media } from "./detect.ts";
import { downloadMedia } from "./route.ts";

/** Runtime message from the player button content script asking for policy, health, capabilities and tab media. */
export const PLAYER_STATE_QUERY = "player-button-state";
/** Runtime message from the player button content script asking to download a detected video. */
export const PLAYER_DOWNLOAD_COMMAND = "player-button-download";
/** Runtime message from the player button content script asking to hide the button on this site. */
export const PLAYER_HIDE_COMMAND = "player-button-hide";
/** Runtime message from the player button content script asking to open/start the engine Web UI. */
export const PLAYER_OPEN_APP_COMMAND = "player-button-open-app";

export interface VideoSourceDescriptor {
  src?: string;
  type?: string;
}

export interface VideoElementDescriptor {
  src?: string;
  currentSrc?: string;
  videoHeight?: number;
  sources?: readonly VideoSourceDescriptor[];
}

export interface PlayerStateReply {
  online: boolean;
  hidden: boolean;
  policy: CapturePolicy;
  hasStreams: boolean | null;
  media: Media[];
}

export interface PlayerActionReply {
  ok: boolean;
  offline?: boolean;
  code?: string;
  policy?: CapturePolicy;
}

export interface PlayerSender {
  tab?: { id?: number | undefined; url?: string | undefined; incognito?: boolean | undefined };
}

export interface PlayerHostTools {
  call<T>(method: string, path: string, body?: unknown, headers?: [string, string][]): Promise<T>;
  policy(): Promise<CapturePolicy>;
  applyPolicy(next: CapturePolicy): Promise<boolean>;
  tabMedia(tabId: number): Media[];
  headersFor(item: { url: string; finalUrl: string; referrer: string; incognito: boolean }): Promise<Array<{ name: string; value: string }>>;
  captureKey(method: string, url: string, body: Uint8Array | null): Promise<string>;
  engineOrigin(): string | undefined;
  openTab(url: string): Promise<unknown>;
}

/** Returns `hidden_button_sites` with `site` added once (normalized hostname) if not already covered. */
export function hiddenSitesAfterAdding(policy: CapturePolicy, site: string): string[] {
  const host = siteOf(site);
  if (host === "") return policy.hidden_button_sites;
  if (policy.hidden_button_sites.some((entry) => onSite(host, entry))) return policy.hidden_button_sites;
  return [...policy.hidden_button_sites, host];
}

function normalizeAddress(url: string): string {
  return url.replace(/#.*$/s, "");
}

function isHttpUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}

function videoCandidates(video: VideoElementDescriptor): Array<{ url: string; type: string }> {
  const list: Array<{ url: string; type: string }> = [];
  if (typeof video.currentSrc === "string" && video.currentSrc !== "") list.push({ url: video.currentSrc, type: "video/*" });
  if (typeof video.src === "string" && video.src !== "") list.push({ url: video.src, type: "video/*" });
  for (const source of video.sources ?? []) {
    if (typeof source.src === "string" && source.src !== "") {
      list.push({ url: source.src, type: source.type || "video/*" });
    }
  }
  return list;
}

function matchDirectCandidate(
  video: VideoElementDescriptor,
  tabMedia: readonly PopupMediaItem[],
): PopupMediaItem | null {
  const drm = tabMedia.some((entry) => entry.protected);
  const height = typeof video.videoHeight === "number" && video.videoHeight > 0 ? video.videoHeight : undefined;
  for (const candidate of videoCandidates(video)) {
    if (!isHttpUrl(candidate.url)) continue;
    const key = normalizeAddress(candidate.url);
    const existing = tabMedia.find((entry) => normalizeAddress(entry.url) === key);
    if (existing !== undefined) return existing;
    const classified = classify({ url: candidate.url, type: candidate.type });
    if (classified !== null) {
      return { ...classified, ...(height !== undefined ? { height } : {}), protected: drm };
    }
  }
  return null;
}

/** Resolves the best downloadable/detected media item for a `<video>` element using DOM sources and tab media. */
export function pickVideoMedia(
  video: VideoElementDescriptor,
  tabMedia: readonly PopupMediaItem[],
): PopupMediaItem | null {
  const direct = matchDirectCandidate(video, tabMedia);
  if (direct !== null) return direct;
  const videos = tabMedia.filter((entry) => !isAudioMedia(entry));
  return videos.find((entry) => entry.kind !== "file") ?? videos[0] ?? null;
}

function isMediaKind(value: unknown): value is Media["kind"] {
  return value === "file" || value === "hls" || value === "dash";
}

function finiteNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function parseMedia(value: unknown): Media | null {
  if (typeof value !== "object" || value === null) return null;
  const row = value as Record<string, unknown>;
  if (!isMediaKind(row.kind) || typeof row.url !== "string" || !isHttpUrl(row.url)) return null;
  if (typeof row.title !== "string" || typeof row.protected !== "boolean") return null;
  const size = finiteNumber(row.size);
  const height = finiteNumber(row.height);
  return {
    kind: row.kind,
    url: row.url,
    title: row.title,
    protected: row.protected,
    ...(size !== undefined ? { size } : {}),
    ...(height !== undefined ? { height } : {}),
  };
}

function errorCode(error: unknown): string {
  return error instanceof Error && error.message !== "" ? error.message : "unknown";
}

async function fetchPolicy(tools: PlayerHostTools): Promise<CapturePolicy | null> {
  try {
    const raw = await tools.call<unknown>("GET", "/capture-policy");
    if (!isCapturePolicy(raw)) return null;
    await tools.applyPolicy(raw);
    return raw;
  } catch {
    return null;
  }
}

async function fetchStreams(tools: PlayerHostTools): Promise<boolean | null> {
  try {
    return hasMediaStreamsCapability(await tools.call<unknown>("GET", "/capabilities"));
  } catch {
    return null;
  }
}

async function handleState(
  href: string,
  sender: PlayerSender,
  tools: PlayerHostTools,
): Promise<PlayerStateReply> {
  const [freshPolicy, hasStreams] = await Promise.all([fetchPolicy(tools), fetchStreams(tools)]);
  const policy = freshPolicy ?? (await tools.policy());
  const pageUrl = sender.tab?.url || href;
  const media = sender.tab?.id !== undefined ? tools.tabMedia(sender.tab.id) : [];
  return {
    online: freshPolicy !== null && hasStreams !== null,
    hidden: hiddenButtonSite(policy, pageUrl),
    policy,
    hasStreams,
    media,
  };
}

async function handleDownload(
  rawMedia: unknown,
  sender: PlayerSender,
  tools: PlayerHostTools,
): Promise<PlayerActionReply> {
  const media = parseMedia(rawMedia);
  if (media === null) return { ok: false, offline: false, code: "media.invalid" };
  try {
    await downloadMedia(
      media,
      { pageUrl: sender.tab?.url ?? "", incognito: sender.tab?.incognito === true },
      {
        call: tools.call,
        headersFor: tools.headersFor,
        captureKey: tools.captureKey,
        engineOrigin: async () => tools.engineOrigin(),
        openTab: tools.openTab,
      },
    );
    return { ok: true };
  } catch (error) {
    return { ok: false, offline: isEngineOffError(error), code: errorCode(error) };
  }
}

async function patchHidden(policy: CapturePolicy, host: string, tools: PlayerHostTools): Promise<CapturePolicy> {
  const hidden_button_sites = hiddenSitesAfterAdding(policy, host);
  const updated = await tools.call<unknown>(
    "PATCH",
    "/capture-policy",
    { hidden_button_sites },
    [["If-Match", quoteRevision(policy.revision)]],
  );
  if (!isCapturePolicy(updated)) throw new Error("capture.policy.invalid");
  await tools.applyPolicy(updated);
  return updated;
}

function hideHost(rawSite: unknown, sender: PlayerSender): string {
  return siteOf(sender.tab?.url ?? "") || siteOf(typeof rawSite === "string" ? rawSite : "");
}

async function patchHiddenWithRetry(host: string, tools: PlayerHostTools): Promise<CapturePolicy> {
  const current = (await fetchPolicy(tools)) ?? (await tools.policy());
  try {
    return await patchHidden(current, host, tools);
  } catch (error) {
    if (errorCode(error) !== "revision.old") throw error;
    const fresh = await fetchPolicy(tools);
    if (fresh === null) throw error;
    return patchHidden(fresh, host, tools);
  }
}

async function handleHide(
  rawSite: unknown,
  sender: PlayerSender,
  tools: PlayerHostTools,
): Promise<PlayerActionReply> {
  const host = hideHost(rawSite, sender);
  if (host === "") return { ok: false, offline: false, code: "site.invalid" };
  try {
    return { ok: true, policy: await patchHiddenWithRetry(host, tools) };
  } catch (error) {
    return { ok: false, offline: isEngineOffError(error), code: errorCode(error) };
  }
}

async function handleOpenApp(tools: PlayerHostTools): Promise<{ ok: boolean }> {
  try {
    await tools.call("GET", "/health");
    await tools.openTab(new URL("/", tools.engineOrigin() ?? ENGINE_ORIGIN).href);
    return { ok: true };
  } catch {
    return { ok: false };
  }
}

/**
 * Handles player-button runtime messages in the background service worker.
 * Returns `true` when the message is handled asynchronously (keeping the Chrome message channel open).
 */
export function answerPlayerMessage(
  message: unknown,
  sender: PlayerSender,
  tools: PlayerHostTools,
  respond: (answer: unknown) => void,
): boolean {
  const row = message as { type?: unknown; href?: unknown; media?: unknown; site?: unknown } | null;
  if (row?.type === PLAYER_STATE_QUERY) {
    void handleState(typeof row.href === "string" ? row.href : "", sender, tools).then(respond);
    return true;
  }
  if (row?.type === PLAYER_DOWNLOAD_COMMAND) {
    void handleDownload(row.media, sender, tools).then(respond);
    return true;
  }
  if (row?.type === PLAYER_HIDE_COMMAND) {
    void handleHide(row.site, sender, tools).then(respond);
    return true;
  }
  if (row?.type === PLAYER_OPEN_APP_COMMAND) {
    void handleOpenApp(tools).then(respond);
    return true;
  }
  return false;
}
