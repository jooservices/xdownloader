export interface CaptureRule {
  site: string;
  types: string[];
  min_bytes: number;
  take_inline: boolean;
}

export interface CapturePolicy {
  enabled: boolean;
  types: string[];
  min_bytes: number;
  skip_sites: string[];
  hidden_button_sites: string[];
  bypass_key: "alt" | "ctrl" | "shift";
  private_windows: boolean;
  take_inline: boolean;
  clipboard: boolean;
  update_rules: boolean;
  site_rules: CaptureRule[];
  revision: number;
}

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
}

const installed = new WeakSet<object>();

function mediaType(value: string | undefined): string {
  if (value === undefined) return "";
  const delimiter = value.indexOf(";");
  return (delimiter === -1 ? value : value.slice(0, delimiter)).trim().toLowerCase();
}

function listedType(actual: string, wanted: string): boolean {
  const expected = mediaType(wanted);
  if (expected === actual || (expected === "pdf" && actual === "application/pdf")) return true;
  if (expected === "audio" && actual.startsWith("audio/")) return true;
  if (expected === "video" && actual.startsWith("video/")) return true;
  return expected.endsWith("/*") && actual.startsWith(expected.slice(0, -1));
}

/** Whether the browser would open this configured media response in a top-level document. */
export function opensInline(
  r: { type: string; disposition?: string; frame: "top" | "sub" },
  policy: CapturePolicy,
): boolean {
  if (!policy.enabled || !policy.take_inline || r.frame !== "top") return false;
  if (r.disposition?.split(";", 1)[0]?.trim().toLowerCase() === "attachment") return false;
  const actual = mediaType(r.type);
  return actual !== "" && policy.types.some((wanted) => listedType(actual, wanted));
}

function siteOf(value: string): string {
  try {
    return new URL(value).hostname.toLowerCase();
  } catch {
    return value.trim().replace(/^\*?\./, "").toLowerCase();
  }
}

function onSite(host: string, site: string): boolean {
  const wanted = siteOf(site);
  return wanted !== "" && (host === wanted || host.endsWith(`.${wanted}`));
}

function sitePolicy(policy: CapturePolicy, url: string): CapturePolicy {
  let host = "";
  try {
    host = new URL(url).hostname.toLowerCase();
  } catch {
    return { ...policy, enabled: false };
  }
  if (policy.skip_sites.some((site) => onSite(host, site))) return { ...policy, enabled: false };
  const rule = policy.site_rules.find((candidate) => onSite(host, candidate.site));
  return rule === undefined
    ? policy
    : { ...policy, types: rule.types, min_bytes: rule.min_bytes, take_inline: rule.take_inline };
}

function header(details: InlineDetails, name: string): string | undefined {
  return details.responseHeaders?.find((row) => row.name.toLowerCase() === name)?.value;
}

function responseSize(details: InlineDetails): number | undefined {
  const range = /\/(\d+)$/.exec(header(details, "content-range") ?? "");
  const raw = range?.[1] ?? header(details, "content-length");
  if (raw === undefined || !/^\d+$/.test(raw)) return undefined;
  const size = Number(raw);
  return Number.isSafeInteger(size) ? size : undefined;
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
  const type = mediaType(header(details, "content-type"));
  return mediaResponse(type) ? type : null;
}

function supported(details: InlineDetails, policy: CapturePolicy, type: string): boolean {
  if (details.incognito === true && !policy.private_windows) return false;
  const disposition = header(details, "content-disposition");
  if (
    !opensInline(
      { type, ...(disposition === undefined ? {} : { disposition }), frame: "top" },
      policy,
    )
  ) {
    return false;
  }
  const size = responseSize(details);
  return size === undefined || size >= policy.min_bytes;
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

async function decide(tools: InlineTools, details: InlineDetails): Promise<string | null> {
  try {
    const type = candidate(details);
    if (type === null) return null;
    const policy = await tools.policy();
    const effective = sitePolicy(policy, details.url);
    if (!supported(details, effective, type)) return null;
    if (tools.browser !== "firefox" && effective.hidden_button_sites.some((site) => onSite(new URL(details.url).hostname.toLowerCase(), site))) {
      return null;
    }
    return type;
  } catch {
    return null;
  }
}

async function firefoxResponse(tools: InlineTools, details: InlineDetails): Promise<{ cancel?: boolean }> {
  if ((await decide(tools, details)) === null) return {};
  try {
    await tools.download(details.url);
    return { cancel: true };
  } catch {
    return {};
  }
}

async function offerResponse(tools: InlineTools, details: InlineDetails): Promise<void> {
  const contentType = await decide(tools, details);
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
