import { captureKey } from "./key.ts";
import type { RequestContext, RequestContextSource } from "./context.ts";
import {
  DEFAULT_POLICY,
  buildMiss,
  decide,
  isEngineOffError,
  siteOf,
  type BypassKey,
  type CaptureMiss,
  type CapturePolicy,
  type Seen,
} from "./policy.ts";

const MAX_BODY_BYTES = 1_048_576;
const POST_TTL_MS = 120_000;

export type FormDetails = Omit<chrome.webRequest.OnBeforeRequestDetails, "requestBody"> & {
  documentUrl?: string;
  originUrl?: string;
  incognito?: boolean;
  requestBody?: {
    error?: string;
    formData?: Record<string, chrome.webRequest.FormDataItem[]>;
    raw?: chrome.webRequest.UploadData[];
  };
};

export interface FormBody {
  type: string;
  base64: string;
}

interface PermissionApi {
  contains(details: chrome.permissions.Permissions): Promise<boolean>;
}

interface WebRequestApi {
  onBeforeRequest: {
    addListener(
      callback: (details: FormDetails) => unknown,
      filter: { urls: string[]; types: string[] },
      extra: string[],
    ): void;
  };
}

interface DownloadEvents {
  onCreated: { addListener(callback: (item: chrome.downloads.DownloadItem) => void | Promise<void>): void };
  onChanged: { addListener(callback: (delta: chrome.downloads.DownloadDelta) => void | Promise<void>): void };
  search(query: chrome.downloads.DownloadQuery): Promise<chrome.downloads.DownloadItem[]>;
}

export interface FormSessionArea {
  get(keys: null | string[]): Promise<Record<string, unknown>>;
  set(items: Record<string, unknown>): Promise<void>;
  remove(keys: string | string[]): Promise<void>;
}

export interface FormTools {
  browser: "chrome" | "edge" | "firefox";
  permissions: PermissionApi;
  webRequest(): WebRequestApi | undefined;
  downloads?: DownloadEvents;
  session?(): FormSessionArea | undefined;
  context(source: RequestContextSource): Promise<RequestContext>;
  call<T>(method: string, path: string, body?: unknown, headers?: [string, string][]): Promise<T>;
  policy?(): Promise<CapturePolicy>;
  reportMiss?(miss: CaptureMiss): Promise<void>;
  recordEngineOff?(miss: Omit<CaptureMiss, "reason">): Promise<void>;
  keyHeld?(key: BypassKey): boolean;
}

interface Submission {
  requestId: string;
  url: string;
  page: string;
  private: boolean;
  key: Promise<string>;
  seenAt: number;
}

interface StoredSubmission {
  requestId: string;
  urlHash: string;
  key: string;
  private: boolean;
  seenAt: number;
}

interface DownloadCapture {
  key: string;
  private: boolean;
}

interface Candidate {
  requestId: string;
  page: string;
  private: boolean;
  key: Promise<string>;
  storageKey?: string;
}

interface Capture {
  id: string;
  state: "waiting" | "receiving" | "refused";
  download_id: string | null;
  reason: string | null;
}

const installed = new WeakSet<object>();
const PENDING_PREFIX = "form-pending:";
const DOWNLOAD_PREFIX = "form-download:";

function base64(bytes: Uint8Array): string {
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 8192) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
  }
  return btoa(binary);
}

function bytesOf(encoded: string): Uint8Array {
  const binary = atob(encoded);
  return Uint8Array.from(binary, (character) => character.charCodeAt(0));
}

function formBytes(details: chrome.webRequest.OnBeforeRequestDetails): Uint8Array | null {
  const request = details.requestBody;
  if (request === undefined || request.error !== undefined || request.formData === undefined) return null;
  const fields = new URLSearchParams();
  for (const [name, values] of Object.entries(request.formData)) {
    for (const value of values) {
      if (typeof value !== "string") return null;
      fields.append(name, value);
    }
  }
  return new TextEncoder().encode(fields.toString());
}

/** Reads parsed form fields without retaining a body larger than the form capture limit. */
export function bodyOf(details: chrome.webRequest.OnBeforeRequestDetails): FormBody | "too_large" | "unknown" {
  const bytes = formBytes(details);
  if (bytes === null) return "unknown";
  if (bytes.byteLength > MAX_BODY_BYTES) return "too_large";
  return { type: "application/x-www-form-urlencoded", base64: base64(bytes) };
}

function pageOf(details: FormDetails): string {
  return details.documentUrl ?? details.originUrl ?? details.initiator ?? "";
}

function formPost(details: FormDetails): boolean {
  return details.method.toUpperCase() === "POST" && details.type === "main_frame" && details.frameId === 0 && details.tabId >= 0;
}

function contextSource(details: FormDetails, page: string): RequestContextSource {
  return {
    url: details.url,
    finalUrl: details.url,
    referrer: page,
    incognito: details.incognito ?? false,
  };
}

async function policyFor(tools: FormTools): Promise<CapturePolicy> {
  return tools.policy === undefined ? DEFAULT_POLICY : tools.policy();
}

async function firefoxPost(tools: FormTools, details: FormDetails): Promise<{ cancel?: boolean }> {
  if (!formPost(details)) return {};
  const body = bodyOf(details);
  if (typeof body === "string") return {};
  const page = pageOf(details);
  try {
    const policy = await policyFor(tools);
    const seen: Seen = {
      link: details.url,
      site: siteOf(details.url),
      name: "",
      content_type: null,
      size: null,
      method: "POST",
      private: details.incognito ?? false,
      key_held: tools.keyHeld?.(policy.bypass_key) ?? false,
      inline: false,
      once: false,
    };
    const verdict = decide(policy, seen);
    if (verdict.kind === "leave") {
      await tools.reportMiss?.(buildMiss(seen, page, verdict.reason));
      return {};
    }
    return await submitFirefoxPost(tools, details, body, page, seen);
  } catch {
    return {};
  }
}

async function submitFirefoxPost(
  tools: FormTools,
  details: FormDetails,
  body: FormBody,
  page: string,
  seen: Seen,
): Promise<{ cancel?: boolean }> {
  try {
    const context = await tools.context(contextSource(details, page));
    if (context.proxy === "unknown") return {};
    const headers = [...context.headers, { name: "Content-Type", value: body.type }];
    const bytes = bytesOf(body.base64);
    const key = await captureKey("POST", details.url, bytes);
    const input = {
      link: details.url,
      method: "POST",
      page,
      headers,
      body_base64: body.base64,
      size: null,
      name: null,
      private: details.incognito ?? false,
      ...(context.proxy === undefined ? {} : { proxy: context.proxy }),
    };
    const capture = await tools.call<Capture>("POST", "/captures", input, [["Idempotency-Key", key]]);
    return capture.state === "refused" ? {} : { cancel: true };
  } catch (error) {
    if (isEngineOffError(error)) {
      await tools.recordEngineOff?.(buildMiss(seen, page, "engine_off"));
    }
    return {};
  }
}

function pageMatches(page: string, referrer: string | undefined): boolean {
  if (page === "" || referrer === undefined || referrer === "") return true;
  try {
    return new URL(page).origin === new URL(referrer).origin;
  } catch {
    return page === referrer;
  }
}

function expire(posts: Submission[], now: number): void {
  for (let index = posts.length - 1; index >= 0; index -= 1) {
    if (now - posts[index]!.seenAt > POST_TTL_MS) posts.splice(index, 1);
  }
}

function parseStoredSubmission(value: unknown): StoredSubmission | null {
  if (typeof value !== "object" || value === null) return null;
  const row = value as Record<string, unknown>;
  if (
    typeof row.requestId !== "string" ||
    typeof row.urlHash !== "string" ||
    typeof row.key !== "string" ||
    typeof row.private !== "boolean" ||
    typeof row.seenAt !== "number"
  ) {
    return null;
  }
  return { requestId: row.requestId, urlHash: row.urlHash, key: row.key, private: row.private, seenAt: row.seenAt };
}

function parseDownloadCapture(value: unknown): DownloadCapture | null {
  if (typeof value !== "object" || value === null) return null;
  const row = value as Record<string, unknown>;
  return typeof row.key === "string" && typeof row.private === "boolean"
    ? { key: row.key, private: row.private }
    : null;
}

function sessionOf(tools: FormTools): FormSessionArea | undefined {
  try {
    return tools.session?.();
  } catch {
    return undefined;
  }
}

async function savePending(tools: FormTools, post: Submission): Promise<void> {
  const session = sessionOf(tools);
  if (session === undefined) return;
  try {
    const [key, urlHash] = await Promise.all([post.key, captureKey("GET", post.url, null)]);
    const stored: StoredSubmission = {
      requestId: post.requestId,
      urlHash,
      key,
      private: post.private,
      seenAt: post.seenAt,
    };
    await session.set({ [`${PENDING_PREFIX}${post.requestId}`]: stored });
  } catch {
    return;
  }
}

async function removeStored(tools: FormTools, keys: string[]): Promise<void> {
  if (keys.length === 0) return;
  try {
    await sessionOf(tools)?.remove(keys);
  } catch {
    return;
  }
}

function localCandidates(posts: Submission[], item: chrome.downloads.DownloadItem): Map<string, Candidate> {
  const candidates = new Map<string, Candidate>();
  for (const post of posts) {
    if (post.url !== item.url || !pageMatches(post.page, item.referrer)) continue;
    candidates.set(post.requestId, { requestId: post.requestId, page: post.page, private: post.private, key: post.key });
  }
  return candidates;
}

async function storedCandidates(
  tools: FormTools,
  item: chrome.downloads.DownloadItem,
  now: number,
): Promise<Map<string, Candidate>> {
  const candidates = new Map<string, Candidate>();
  const session = sessionOf(tools);
  if (session === undefined) return candidates;
  try {
    const entries = await session.get(null);
    const expired: string[] = [];
    const urlHash = await captureKey("GET", item.url, null);
    for (const [storageKey, value] of Object.entries(entries)) {
      if (!storageKey.startsWith(PENDING_PREFIX)) continue;
      const post = parseStoredSubmission(value);
      if (post === null) continue;
      if (now - post.seenAt > POST_TTL_MS) {
        expired.push(storageKey);
        continue;
      }
      if (post.urlHash !== urlHash) continue;
      candidates.set(post.requestId, {
        requestId: post.requestId,
        page: item.referrer ?? "",
        private: post.private,
        key: Promise.resolve(post.key),
        storageKey,
      });
    }
    await removeStored(tools, expired);
  } catch {
    // The in-memory request record still allows this download to be matched.
  }
  return candidates;
}

async function discardCandidates(tools: FormTools, posts: Submission[], candidates: Candidate[]): Promise<void> {
  for (const candidate of candidates) {
    const local = posts.find((entry) => entry.requestId === candidate.requestId);
    if (local !== undefined) posts.splice(posts.indexOf(local), 1);
  }
  const keys = candidates.flatMap((candidate) => candidate.storageKey === undefined ? [] : [candidate.storageKey]);
  await removeStored(tools, keys);
}

function combineCandidates(...sets: Map<string, Candidate>[]): Map<string, Candidate> {
  const combined = new Map<string, Candidate>();
  for (const set of sets) {
    for (const [requestId, candidate] of set) combined.set(requestId, candidate);
  }
  return combined;
}

async function takeSubmission(
  tools: FormTools,
  posts: Submission[],
  item: chrome.downloads.DownloadItem,
): Promise<Submission | null> {
  const now = Date.now();
  expire(posts, now);
  const candidates = combineCandidates(localCandidates(posts, item), await storedCandidates(tools, item, now));
  if (candidates.size > 1) await discardCandidates(tools, posts, [...candidates.values()]);
  if (candidates.size !== 1) {
    return null;
  }
  const found = candidates.values().next().value as Candidate;
  const local = posts.find((entry) => entry.requestId === found.requestId);
  if (local !== undefined) posts.splice(posts.indexOf(local), 1);
  if (found.storageKey !== undefined) await removeStored(tools, [found.storageKey]);
  return {
    requestId: found.requestId,
    url: item.url,
    page: found.page,
    private: found.private,
    key: found.key,
    seenAt: now,
  };
}

function nameOf(path: string): string | null {
  const name = path.split(/[\\/]/).pop();
  return name === undefined || name === "" ? null : name;
}

async function postFinished(
  tools: FormTools,
  input: Record<string, unknown>,
  key: string,
  seen: Seen,
  page: string,
): Promise<boolean> {
  try {
    await tools.call<Capture>("POST", "/captures", input, [["Idempotency-Key", key]]);
    return true;
  } catch (error) {
    if (isEngineOffError(error)) {
      await tools.recordEngineOff?.(buildMiss(seen, page, "engine_off"));
    }
    return false;
  }
}

function finishedSeen(item: chrome.downloads.DownloadItem, name: string | null, post: DownloadCapture): Seen {
  return {
    link: item.url,
    site: siteOf(item.url),
    name: name ?? "",
    content_type: item.mime ?? null,
    size: item.fileSize,
    method: "POST",
    private: post.private,
    key_held: false,
    inline: false,
    once: false,
  };
}

async function importFinished(tools: FormTools, downloads: DownloadEvents, id: number, post: DownloadCapture): Promise<boolean> {
  try {
    const item = (await downloads.search({ id })).find((result) => result.id === id && result.state === "complete");
    if (item === undefined || !Number.isSafeInteger(item.fileSize) || item.fileSize < 0 || item.filename === "") return false;
    const path = item.filename.replaceAll("\\", "/");
    const name = nameOf(path);
    const seen = finishedSeen(item, name, post);
    const verdict = decide(await policyFor(tools), seen);
    const page = item.referrer ?? "";
    if (verdict.kind === "leave") {
      await tools.reportMiss?.(buildMiss(seen, page, verdict.reason));
      return true;
    }
    const input = {
      link: item.url,
      method: "POST",
      page,
      headers: [],
      size: item.fileSize,
      name,
      private: post.private,
      finished: { path, size: item.fileSize },
    };
    return await postFinished(tools, input, post.key, seen, page);
  } catch {
    return false;
  }
}

function downloadKey(id: number): string {
  return `${DOWNLOAD_PREFIX}${String(id)}`;
}

async function saveDownload(tools: FormTools, id: number, job: DownloadCapture): Promise<void> {
  try {
    await sessionOf(tools)?.set({ [downloadKey(id)]: job });
  } catch {
    return;
  }
}

async function readDownload(tools: FormTools, id: number): Promise<DownloadCapture | null> {
  try {
    const rows = await sessionOf(tools)?.get([downloadKey(id)]);
    return rows === undefined ? null : parseDownloadCapture(rows[downloadKey(id)]);
  } catch {
    return null;
  }
}

async function importSavedDownloads(
  tools: FormTools,
  importJob: (id: number, job: DownloadCapture) => Promise<void>,
): Promise<void> {
  const session = sessionOf(tools);
  if (session === undefined) return;
  try {
    const entries = await session.get(null);
    for (const [key, value] of Object.entries(entries)) {
      if (!key.startsWith(DOWNLOAD_PREFIX)) continue;
      const job = parseDownloadCapture(value);
      const id = Number(key.slice(DOWNLOAD_PREFIX.length));
      if (job === null || !Number.isSafeInteger(id) || id < 0) continue;
      await importJob(id, job);
    }
  } catch {
    return;
  }
}

async function importOnce(
  tools: FormTools,
  downloads: DownloadEvents,
  id: number,
  job: DownloadCapture,
  jobs: Map<number, DownloadCapture>,
  completed: Set<number>,
  active: Set<number>,
): Promise<void> {
  if (active.has(id)) return;
  active.add(id);
  try {
    if (!(await importFinished(tools, downloads, id, job))) return;
    completed.delete(id);
    jobs.delete(id);
    await removeStored(tools, [downloadKey(id)]);
  } finally {
    active.delete(id);
  }
}

function watchBrowserDownloads(tools: FormTools, downloads: DownloadEvents, webRequest: WebRequestApi): void {
  const posts: Submission[] = [];
  const jobs = new Map<number, DownloadCapture>();
  const completed = new Set<number>();
  const active = new Set<number>();
  webRequest.onBeforeRequest.addListener((details) => {
    if (!formPost(details)) return;
    const bytes = formBytes(details);
    if (bytes === null) return;
    const page = pageOf(details);
    const post: Submission = {
      requestId: details.requestId,
      url: details.url,
      page,
      private: details.incognito ?? false,
      key: captureKey("POST", details.url, bytes),
      seenAt: Date.now(),
    };
    expire(posts, post.seenAt);
    posts.push(post);
    void savePending(tools, post);
  }, { urls: ["http://*/*", "https://*/*"], types: ["main_frame"] }, ["requestBody"]);
  downloads.onCreated.addListener(async (item) => {
    try {
      const post = await takeSubmission(tools, posts, item);
      if (post === null) return;
      const job = { key: await post.key, private: post.private };
      jobs.set(item.id, job);
      await saveDownload(tools, item.id, job);
      if (item.state === "complete" || completed.has(item.id)) await importOnce(tools, downloads, item.id, job, jobs, completed, active);
    } catch {
      return;
    }
  });
  downloads.onChanged.addListener(async (delta) => {
    try {
      if (delta.state === undefined) return;
      if (delta.state.current === "complete") completed.add(delta.id);
      const post = jobs.get(delta.id) ?? await readDownload(tools, delta.id);
      if (post === null) return;
      if (delta.state.current === "interrupted") {
        jobs.delete(delta.id);
        await removeStored(tools, [downloadKey(delta.id)]);
        return;
      }
      if (delta.state.current !== "complete") return;
      await importOnce(tools, downloads, delta.id, post, jobs, completed, active);
    } catch {
      return;
    }
  });
  void importSavedDownloads(tools, (id, job) => importOnce(tools, downloads, id, job, jobs, completed, active));
}

async function hasPermission(tools: FormTools): Promise<boolean> {
  const permissions: chrome.runtime.ManifestPermission[] =
    tools.browser === "firefox" ? ["webRequest", "webRequestBlocking"] : ["webRequest"];
  try {
    return await tools.permissions.contains({ permissions, origins: ["<all_urls>"] });
  } catch {
    return false;
  }
}

/** Watches form POSTs only after the optional webRequest rights have been granted. */
export async function watchForms(tools: FormTools): Promise<void> {
  if (!(await hasPermission(tools))) return;
  const webRequest = tools.webRequest();
  if (webRequest === undefined || installed.has(webRequest)) return;
  if (tools.browser === "firefox") {
    webRequest.onBeforeRequest.addListener(
      (details) => firefoxPost(tools, details),
      { urls: ["http://*/*", "https://*/*"], types: ["main_frame"] },
      ["requestBody", "blocking"],
    );
  } else if (tools.downloads !== undefined) {
    watchBrowserDownloads(tools, tools.downloads, webRequest);
  } else {
    return;
  }
  installed.add(webRequest);
}
