import {
  buildMiss,
  decide,
  hiddenButtonSite,
  mediaType,
  nameFromLink,
  siteOf,
  type BypassKey,
  type CaptureMiss,
  type CapturePolicy,
  type CaptureRule,
  type Seen,
} from "./policy.ts";

export type { CapturePolicy, CaptureRule };

export interface InlineDetails {
  url: string;
  type: string;
  frameId: number;
  tabId: number;
  method?: string;
  statusCode?: number;
  incognito?: boolean;
  responseHeaders?: { name: string; value?: string }[];
}

export interface InlineOffer {
  tabId: number;
  url: string;
  type: string;
}

export function inlineOfferKey(tabId: number): string {
  return `inline-offer:${String(tabId)}`;
}

interface PermissionApi {
  contains(details: chrome.permissions.Permissions): Promise<boolean>;
}

interface WebRequestApi {
  onHeadersReceived: {
    addListener(
      callback: (details: InlineDetails) => unknown,
      filter: { urls: string[] },
      extra: string[],
    ): void;
  };
}

export interface InlineTools {
  browser: "chrome" | "edge" | "firefox";
  permissions: PermissionApi;
  webRequest(): WebRequestApi | undefined;
  policy(): Promise<CapturePolicy>;
  download(url: string): Promise<number>;
  offer(offer: InlineOffer): Promise<void>;
  clearOffer(tabId: number): Promise<void>;
  reportMiss?(miss: CaptureMiss): Promise<void>;
  keyHeld?(key: BypassKey): boolean;
}

const installed = new WeakSet<object>();

/** Whether the browser would open this configured media response in a top-level document. */
export function opensInline(
  r: { type: string; disposition?: string; frame: "top" | "sub" },
  policy: CapturePolicy,
): boolean {
  if (r.frame !== "top") return false;
  if (r.disposition?.split(";", 1)[0]?.trim().toLowerCase() === "attachment") return false;
  const seen: Seen = {
    link: "",
    site: "",
    name: "",
    content_type: r.type === "" ? null : r.type,
    size: null,
    method: "GET",
    private: false,
    key_held: false,
    inline: true,
    once: false,
  };
  return decide(policy, seen).kind === "take";
}

function header(details: InlineDetails, name: string): string | undefined {
  return details.responseHeaders?.find((row) => row.name.toLowerCase() === name)?.value;
}

function responseSize(details: InlineDetails): number | null {
  const range = /\/(\d+)$/.exec(header(details, "content-range") ?? "");
  const raw = range?.[1] ?? header(details, "content-length");
  if (raw === undefined || !/^\d+$/.test(raw)) return null;
  const size = Number(raw);
  return Number.isSafeInteger(size) ? size : null;
}

function topLevel(details: InlineDetails): boolean {
  return details.type === "main_frame" && details.frameId === 0 && details.tabId >= 0;
}

function getRequest(details: InlineDetails): boolean {
  return (details.method ?? "GET").toUpperCase() === "GET";
}

function successfulResponse(details: InlineDetails): boolean {
  const status = details.statusCode;
  return status === undefined || (status >= 200 && status < 300);
}

function attachment(details: InlineDetails): boolean {
  return header(details, "content-disposition")?.split(";", 1)[0]?.trim().toLowerCase() === "attachment";
}

function mediaResponse(type: string): boolean {
  return type === "application/pdf" || type.startsWith("audio/") || type.startsWith("video/");
}

function candidate(details: InlineDetails): string | null {
  if (!topLevel(details)) return null;
  if (!getRequest(details) || !successfulResponse(details) || attachment(details)) return null;
  const type = mediaType(header(details, "content-type") ?? "");
  return mediaResponse(type) ? type : null;
}

function validHttpUrl(raw: string): boolean {
  try {
    new URL(raw);
    return true;
  } catch {
    return false;
  }
}

async function permissionGranted(tools: InlineTools): Promise<boolean> {
  const permissions: chrome.runtime.ManifestPermission[] =
    tools.browser === "firefox" ? ["webRequest", "webRequestBlocking"] : ["webRequest"];
  try {
    return await tools.permissions.contains({ permissions, origins: ["<all_urls>"] });
  } catch {
    return false;
  }
}

function inlineSeen(details: InlineDetails, type: string, keyHeld: boolean): Seen {
  return {
    link: details.url,
    site: siteOf(details.url),
    name: nameFromLink(details.url),
    content_type: type,
    size: responseSize(details),
    method: (details.method ?? "GET").toUpperCase(),
    private: details.incognito === true,
    key_held: keyHeld,
    inline: true,
    once: false,
  };
}

async function decideInline(tools: InlineTools, details: InlineDetails): Promise<string | null> {
  try {
    const type = candidate(details);
    if (type === null || !validHttpUrl(details.url)) return null;
    const policy = await tools.policy();
    const seen = inlineSeen(details, type, tools.keyHeld?.(policy.bypass_key) ?? false);
    const verdict = decide(policy, seen);
    if (verdict.kind === "leave") {
      await tools.reportMiss?.(buildMiss(seen, "", verdict.reason));
      return null;
    }
    if (tools.browser !== "firefox" && hiddenButtonSite(policy, details.url)) return null;
    return type;
  } catch {
    return null;
  }
}

async function firefoxResponse(tools: InlineTools, details: InlineDetails): Promise<{ cancel?: boolean }> {
  if ((await decideInline(tools, details)) === null) return {};
  try {
    await tools.download(details.url);
    return { cancel: true };
  } catch {
    return {};
  }
}

async function offerResponse(tools: InlineTools, details: InlineDetails): Promise<void> {
  const contentType = await decideInline(tools, details);
  if (contentType === null) {
    if (topLevel(details)) await tools.clearOffer(details.tabId).catch(() => undefined);
    return;
  }
  await tools.offer({ tabId: details.tabId, url: details.url, type: contentType }).catch(() => undefined);
}

function listenerFor(tools: InlineTools): (details: InlineDetails) => unknown {
  if (tools.browser === "firefox") return (details) => firefoxResponse(tools, details);
  return (details) => {
    void offerResponse(tools, details);
    return undefined;
  };
}

/** Registers top-level inline response watching after the optional webRequest rights are present. */
export async function watchInline(tools: InlineTools): Promise<void> {
  if (!(await permissionGranted(tools))) return;
  const webRequest = tools.webRequest();
  if (webRequest === undefined) return;
  if (installed.has(webRequest)) return;
  const extra = tools.browser === "firefox" ? ["responseHeaders", "blocking"] : ["responseHeaders"];
  webRequest.onHeadersReceived.addListener(listenerFor(tools), { urls: ["http://*/*", "https://*/*"] }, extra);
  installed.add(webRequest);
}
