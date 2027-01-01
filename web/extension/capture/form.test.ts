import { describe, expect, it, vi } from "vitest";
import { BridgeError } from "../bridge/port.ts";
import { captureKey } from "./key.ts";
import { bodyOf, watchForms, type FormDetails, type FormSessionArea, type FormTools } from "./form.ts";
import { DEFAULT_POLICY, type CaptureMiss, type CapturePolicy } from "./policy.ts";

const allowForms: CapturePolicy = { ...DEFAULT_POLICY, min_bytes: 0, private_windows: true };

const bodyDetails = (extra: Partial<FormDetails> = {}): FormDetails => ({
  requestId: "request-1",
  url: "https://billing.test/invoice",
  method: "POST",
  type: "main_frame",
  frameId: 0,
  tabId: 9,
  timeStamp: 10,
  requestBody: { formData: { invoice: ["42"], note: ["café", "ready"] } },
  ...extra,
});

function memorySession(initial: Record<string, unknown> = {}) {
  const data = { ...initial };
  const area: FormSessionArea = {
    async get(keys) {
      if (keys === null) return { ...data };
      return Object.fromEntries(keys.flatMap((key) => key in data ? [[key, data[key]]] : []));
    },
    async set(items) {
      Object.assign(data, items);
    },
    async remove(keys) {
      for (const key of typeof keys === "string" ? [keys] : keys) delete data[key];
    },
  };
  return { area, data };
}

function rig(browser: FormTools["browser"], allowed = true, session = memorySession()) {
  let requestListener: ((details: FormDetails) => unknown) | undefined;
  let createdListener: ((item: chrome.downloads.DownloadItem) => void | Promise<void>) | undefined;
  let changedListener: ((delta: chrome.downloads.DownloadDelta) => void | Promise<void>) | undefined;
  const api = {
    onBeforeRequest: {
      addListener: vi.fn((listener: typeof requestListener) => {
        requestListener = listener;
      }),
    },
  };
  const created = {
      addListener: vi.fn((listener: typeof createdListener) => {
      createdListener = listener;
    }),
  };
  const changed = {
      addListener: vi.fn((listener: typeof changedListener) => {
      changedListener = listener;
    }),
  };
  const contains = vi.fn(async () => allowed);
  const calls: { method: string; path: string; body: unknown; headers?: [string, string][] }[] = [];
  const tools: FormTools = {
    browser,
    permissions: { contains },
    webRequest: vi.fn(() => api),
    downloads: browser === "firefox" ? undefined : {
      onCreated: created,
      onChanged: changed,
      search: vi.fn(async () => [{
        id: 7,
        url: "https://billing.test/invoice",
        finalUrl: "https://billing.test/invoice",
        referrer: "https://billing.test/form",
        filename: "C:\\Users\\me\\Downloads\\invoice.zip",
        fileSize: 83,
        state: "complete",
        incognito: false,
      } as chrome.downloads.DownloadItem]),
    },
    session: () => session.area,
    context: async () => ({
      headers: [{ name: "Cookie", value: "session=private" }, { name: "Referer", value: "https://billing.test/form" }],
      cookiePermission: true,
      proxy: { type: "http", host: "proxy.test", port: 8080, bypass: [] },
    }),
    call: async (method, path, body, headers) => {
      calls.push({ method, path, body, headers });
      return { id: "cap_1", state: "receiving", download_id: "dl_1", reason: null };
    },
    policy: async () => allowForms,
  };
  return {
    tools,
    api,
    created,
    changed,
    contains,
    calls,
    session,
    fireRequest: (details: FormDetails) => requestListener?.(details),
    fireCreated: (item: chrome.downloads.DownloadItem) => createdListener?.(item),
    fireChanged: (delta: chrome.downloads.DownloadDelta) => changedListener?.(delta),
  };
}

describe("bodyOf", () => {
  it("serializes parsed form values as URL-encoded UTF-8 and preserves repeated values", () => {
    const result = bodyOf(bodyDetails());
    expect(result).toEqual({
      type: "application/x-www-form-urlencoded",
      base64: btoa("invoice=42&note=caf%C3%A9&note=ready"),
    });
  });

  it("accepts a form body up to 1 MiB and marks a larger one too_large", () => {
    expect(bodyOf(bodyDetails({ requestBody: { formData: { value: ["x".repeat(1_048_570)] } } }))).not.toBe("too_large");
    expect(bodyOf(bodyDetails({ requestBody: { formData: { value: ["x".repeat(1_048_571)] } } }))).toBe("too_large");
  });

  it("returns unknown when form values are unavailable or cannot be represented", () => {
    expect(bodyOf(bodyDetails({ requestBody: undefined }))).toBe("unknown");
    expect(bodyOf(bodyDetails({ requestBody: { error: "unavailable" } }))).toBe("unknown");
    expect(bodyOf(bodyDetails({ requestBody: { raw: [{ file: "private-file" }] } }))).toBe("unknown");
    expect(bodyOf(bodyDetails({ requestBody: { formData: { upload: [new ArrayBuffer(1)] } } }))).toBe("unknown");
  });
});

describe("watchForms", () => {
  it("Firefox sends one form capture then cancels the original POST", async () => {
    const fake = rig("firefox");
    await watchForms(fake.tools);
    expect(fake.contains).toHaveBeenCalledWith({
      permissions: ["webRequest", "webRequestBlocking"],
      origins: ["<all_urls>"],
    });
    expect(fake.api.onBeforeRequest.addListener.mock.calls[0]?.[2]).toEqual(["requestBody", "blocking"]);
    await expect(fake.fireRequest(bodyDetails({ originUrl: "https://billing.test/form", incognito: true }))).resolves.toEqual({ cancel: true });
    expect(fake.calls).toHaveLength(1);
    expect(fake.calls[0]).toMatchObject({ method: "POST", path: "/captures" });
    expect(fake.calls[0]?.body).toMatchObject({
      link: "https://billing.test/invoice",
      method: "POST",
      page: "https://billing.test/form",
      headers: [
        { name: "Cookie", value: "session=private" },
        { name: "Referer", value: "https://billing.test/form" },
        { name: "Content-Type", value: "application/x-www-form-urlencoded" },
      ],
      body_base64: btoa("invoice=42&note=caf%C3%A9&note=ready"),
      private: true,
    });
    expect(fake.calls[0]?.headers?.[0]?.[0]).toBe("Idempotency-Key");
  });

  it("leaves oversized and unsupported Firefox requests in the browser", async () => {
    const fake = rig("firefox");
    await watchForms(fake.tools);
    await expect(fake.fireRequest(bodyDetails({ requestBody: { formData: { value: ["x".repeat(1_048_577)] } } }))).resolves.toEqual({});
    await expect(fake.fireRequest(bodyDetails({ requestBody: undefined }))).resolves.toEqual({});
    expect(fake.calls).toEqual([]);
  });

  it("lets Firefox submit once if the engine refuses the capture", async () => {
    const fake = rig("firefox");
    fake.tools.call = async () => ({ id: "cap_1", state: "refused", download_id: null, reason: "capture.refused" });
    await watchForms(fake.tools);
    await expect(fake.fireRequest(bodyDetails())).resolves.toEqual({});
  });

  it("does not cancel when proxy details are unavailable or context reading fails", async () => {
    const unknown = rig("firefox");
    unknown.tools.context = async () => ({ headers: [], cookiePermission: false, proxy: "unknown" });
    await watchForms(unknown.tools);
    await expect(unknown.fireRequest(bodyDetails())).resolves.toEqual({});
    expect(unknown.calls).toEqual([]);

    const broken = rig("firefox");
    broken.tools.context = async () => Promise.reject(new Error("context unavailable"));
    await watchForms(broken.tools);
    await expect(broken.fireRequest(bodyDetails())).resolves.toEqual({});
    expect(broken.calls).toEqual([]);
  });

  it("omits an unavailable proxy and falls back when capture fails", async () => {
    const noProxy = rig("firefox");
    noProxy.tools.context = async () => ({ headers: [], cookiePermission: false, proxy: undefined });
    await watchForms(noProxy.tools);
    await expect(noProxy.fireRequest(bodyDetails({ initiator: undefined }))).resolves.toEqual({ cancel: true });
    expect(noProxy.calls[0]?.body).not.toHaveProperty("proxy");
    expect(noProxy.calls[0]?.body).toMatchObject({ page: "" });

    const broken = rig("firefox");
    broken.tools.call = async () => Promise.reject(new Error("host missing"));
    await watchForms(broken.tools);
    await expect(broken.fireRequest(bodyDetails())).resolves.toEqual({});
  });

  it("prefers documentUrl when reading Firefox request context", async () => {
    const fake = rig("firefox");
    await watchForms(fake.tools);
    await expect(fake.fireRequest(bodyDetails({ documentUrl: "https://billing.test/document", originUrl: "https://billing.test/origin" }))).resolves.toEqual({ cancel: true });
    expect(fake.calls[0]?.body).toMatchObject({ page: "https://billing.test/document" });
  });

  it("keeps non top-level and non-POST requests in Firefox", async () => {
    const fake = rig("firefox");
    await watchForms(fake.tools);
    await expect(fake.fireRequest(bodyDetails({ type: "sub_frame", frameId: 2 }))).resolves.toEqual({});
    await expect(fake.fireRequest(bodyDetails({ method: "GET" }))).resolves.toEqual({});
    await expect(fake.fireRequest(bodyDetails({ tabId: -1 }))).resolves.toEqual({});
    expect(fake.calls).toEqual([]);
  });

  it("does not access webRequest without the optional permission", async () => {
    const fake = rig("firefox", false);
    await watchForms(fake.tools);
    expect(fake.tools.webRequest).not.toHaveBeenCalled();
    expect(fake.api.onBeforeRequest.addListener).not.toHaveBeenCalled();
  });

  it("ignores an unavailable permission check, webRequest API, or Chrome downloads API", async () => {
    const failedPermission = rig("firefox");
    failedPermission.tools.permissions.contains = async () => Promise.reject(new Error("permissions unavailable"));
    await watchForms(failedPermission.tools);
    expect(failedPermission.tools.webRequest).not.toHaveBeenCalled();

    const missingRequestApi = rig("firefox");
    missingRequestApi.tools.webRequest = () => undefined;
    await watchForms(missingRequestApi.tools);
    expect(missingRequestApi.api.onBeforeRequest.addListener).not.toHaveBeenCalled();

    const missingDownloads = rig("chrome");
    missingDownloads.tools.downloads = undefined;
    await watchForms(missingDownloads.tools);
    expect(missingDownloads.api.onBeforeRequest.addListener).not.toHaveBeenCalled();
  });

  it("does not register duplicate listeners for the same webRequest API", async () => {
    const fake = rig("firefox");
    await watchForms(fake.tools);
    await watchForms(fake.tools);
    expect(fake.api.onBeforeRequest.addListener).toHaveBeenCalledTimes(1);
  });

  it.each(["chrome", "edge"] as const)("imports a finished browser POST on %s without sending its body again", async (browser) => {
    const fake = rig(browser);
    await watchForms(fake.tools);
    expect(fake.api.onBeforeRequest.addListener.mock.calls[0]?.[2]).toEqual(["requestBody"]);
    fake.fireRequest(bodyDetails({ initiator: "https://billing.test", originUrl: undefined }));
    await fake.fireCreated({
      id: 7,
      url: "https://billing.test/invoice",
      finalUrl: "https://billing.test/invoice",
      referrer: "https://billing.test/form",
      filename: "",
      fileSize: -1,
      state: "in_progress",
      incognito: false,
    } as chrome.downloads.DownloadItem);
    await fake.fireChanged({ id: 7, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
    await vi.waitFor(() => expect(fake.calls).toHaveLength(1));
    expect(fake.calls[0]).toMatchObject({ method: "POST", path: "/captures" });
    expect(fake.calls[0]?.body).toMatchObject({
      link: "https://billing.test/invoice",
      method: "POST",
      page: "https://billing.test/form",
      headers: [],
      size: 83,
      name: "invoice.zip",
      private: false,
      finished: { path: "C:/Users/me/Downloads/invoice.zip", size: 83 },
    });
    expect(fake.calls[0]?.body).not.toHaveProperty("body_base64");
    expect(fake.calls[0]?.headers?.[0]?.[0]).toBe("Idempotency-Key");
  });

  it("imports a large Chrome form download because the browser body is not forwarded", async () => {
    const fake = rig("chrome");
    await watchForms(fake.tools);
    fake.fireRequest(bodyDetails({ requestBody: { formData: { value: ["x".repeat(2_097_152)] } } }));
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "in_progress" } as chrome.downloads.DownloadItem);
    await fake.fireChanged({ id: 7, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
    await vi.waitFor(() => expect(fake.calls).toHaveLength(1));
    expect(fake.calls[0]?.body).not.toHaveProperty("body_base64");
    expect(fake.calls[0]?.body).toMatchObject({ finished: { path: "C:/Users/me/Downloads/invoice.zip", size: 83 } });
  });

  it("resumes the completed browser import after the background worker restarts", async () => {
    const session = memorySession();
    const firstWorker = rig("chrome", true, session);
    await watchForms(firstWorker.tools);
    firstWorker.fireRequest(bodyDetails({ requestId: "persisted-request" }));
    await vi.waitFor(() => expect(session.data["form-pending:persisted-request"]).toBeDefined());

    const secondWorker = rig("chrome", true, session);
    await watchForms(secondWorker.tools);
    await secondWorker.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "in_progress" } as chrome.downloads.DownloadItem);
    await vi.waitFor(() => expect(session.data["form-download:7"]).toBeDefined());

    const restartedWorker = rig("chrome", true, session);
    await watchForms(restartedWorker.tools);
    await vi.waitFor(() => expect(restartedWorker.calls).toHaveLength(1));
    expect(restartedWorker.calls[0]?.body).toMatchObject({ method: "POST", finished: { size: 83 } });
  });

  it("does not associate an ambiguous browser download with multiple same-URL form posts", async () => {
    const fake = rig("chrome");
    await watchForms(fake.tools);
    fake.fireRequest(bodyDetails({ requestId: "first" }));
    fake.fireRequest(bodyDetails({ requestId: "second", requestBody: { formData: { invoice: ["43"] } } }));
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "", state: "in_progress" } as chrome.downloads.DownloadItem);
    await fake.fireChanged({ id: 7, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
    await Promise.resolve();
    expect(fake.calls).toEqual([]);
  });

  it("rejects ambiguous persisted posts without a referrer", async () => {
    const urlHash = await captureKey("GET", "https://billing.test/invoice", null);
    const session = memorySession({
      "form-pending:first": { requestId: "first", urlHash, key: "key1", private: false, seenAt: Date.now() },
      "form-pending:second": { requestId: "second", urlHash, key: "key2", private: false, seenAt: Date.now() },
    });
    const fake = rig("chrome", true, session);
    await watchForms(fake.tools);
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: undefined, state: "in_progress" } as chrome.downloads.DownloadItem);
    expect(session.data["form-pending:first"]).toBeUndefined();
    expect(session.data["form-pending:second"]).toBeUndefined();
    expect(fake.calls).toEqual([]);
  });

  it("ignores Chrome main-frame requests that are not supported form POSTs", async () => {
    const fake = rig("chrome");
    await watchForms(fake.tools);
    fake.fireRequest(bodyDetails({ method: "GET" }));
    fake.fireRequest(bodyDetails({ requestBody: undefined }));
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", state: "complete" } as chrome.downloads.DownloadItem);
    expect(fake.calls).toEqual([]);
  });

  it("discards malformed, expired, unrelated, and non-form session entries", async () => {
    const urlHash = await captureKey("GET", "https://billing.test/invoice", null);
    const session = memorySession({
      "other:record": { any: true },
      "form-pending:malformed": "not a record",
      "form-pending:null": null,
      "form-pending:bad-url-hash": { requestId: "bad-url-hash", urlHash: 9, key: "k", private: false, seenAt: Date.now() },
      "form-pending:bad-key": { requestId: "bad-key", urlHash: "h", key: 9, private: false, seenAt: Date.now() },
      "form-pending:bad-private": { requestId: "bad-private", urlHash: "h", key: "k", private: "no", seenAt: Date.now() },
      "form-pending:bad-time": { requestId: "bad-time", urlHash: "h", key: "k", private: false, seenAt: "now" },
      "form-pending:expired": { requestId: "expired", urlHash, key: "key", private: false, seenAt: Date.now() - 120_001 },
      "form-pending:other-url": { requestId: "other-url", urlHash: "different", key: "key", private: false, seenAt: Date.now() },
      "form-download:bad-job": { key: 9, private: false },
      "form-download:bad-id": { key: "key", private: false },
      "form-download:-1": { key: "key", private: false },
      "form-download:11": { key: "key", private: false },
    });
    const fake = rig("chrome", true, session);
    await watchForms(fake.tools);
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "in_progress" } as chrome.downloads.DownloadItem);
    expect(session.data["form-pending:expired"]).toBeUndefined();
    expect(session.data["form-pending:malformed"]).toBe("not a record");
    expect(session.data["form-pending:null"]).toBeNull();
    expect(fake.calls).toEqual([]);
  });

  it("expires local requests and avoids mismatching an unrelated page", async () => {
    const fake = rig("chrome");
    fake.tools.session = () => undefined;
    await watchForms(fake.tools);
    const now = Date.now();
    const time = vi.spyOn(Date, "now").mockReturnValue(now);
    fake.fireRequest(bodyDetails({ initiator: "not a URL" }));
    time.mockReturnValue(now + 120_001);
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "not a URL", state: "in_progress" } as chrome.downloads.DownloadItem);
    expect(fake.session.data).toEqual({});
    expect(fake.calls).toEqual([]);
    time.mockRestore();

    const mismatch = rig("chrome");
    mismatch.tools.session = () => undefined;
    await watchForms(mismatch.tools);
    mismatch.fireRequest(bodyDetails({ initiator: "not a URL" }));
    await mismatch.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "another page", state: "complete" } as chrome.downloads.DownloadItem);
    expect(mismatch.calls).toEqual([]);
  });

  it("uses an in-memory request when session storage errors and clears a finished job after import", async () => {
    const fake = rig("chrome");
    const session = fake.session.area;
    session.get = async () => Promise.reject(new Error("storage read failed"));
    session.set = async () => Promise.reject(new Error("storage write failed"));
    session.remove = async () => Promise.reject(new Error("storage remove failed"));
    await watchForms(fake.tools);
    fake.fireRequest(bodyDetails());
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "in_progress" } as chrome.downloads.DownloadItem);
    await fake.fireChanged({ id: 7, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
    expect(fake.calls).toHaveLength(1);
  });

  it("imports a browser item that was already complete and uses its basename", async () => {
    const fake = rig("chrome");
    const downloads = fake.tools.downloads;
    if (downloads === undefined) throw new Error("downloads API missing");
    downloads.search = async () => [{
      id: 7,
      url: "https://billing.test/invoice",
      referrer: undefined,
      filename: "C:\\Users\\me\\Downloads\\",
      fileSize: 0,
      state: "complete",
    } as chrome.downloads.DownloadItem];
    await watchForms(fake.tools);
    fake.fireRequest(bodyDetails());
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", state: "complete" } as chrome.downloads.DownloadItem);
    expect(fake.calls[0]?.body).toMatchObject({ page: "", name: null, finished: { size: 0 } });
    expect(fake.session.data["form-download:7"]).toBeUndefined();
  });

  it("keeps a completed event until the matching created event has finished matching", async () => {
    const fake = rig("chrome");
    await watchForms(fake.tools);
    fake.fireRequest(bodyDetails());
    const created = fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "in_progress" } as chrome.downloads.DownloadItem);
    const changed = fake.fireChanged({ id: 7, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
    await Promise.all([created, changed]);
    await vi.waitFor(() => expect(fake.calls).toHaveLength(1));
  });

  it("clears interrupted jobs and ignores progress deltas", async () => {
    const fake = rig("chrome");
    await watchForms(fake.tools);
    fake.fireRequest(bodyDetails());
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "in_progress" } as chrome.downloads.DownloadItem);
    await fake.fireChanged({ id: 7, state: { current: "in_progress" } } as chrome.downloads.DownloadDelta);
    expect(fake.session.data["form-download:7"]).toBeDefined();
    await fake.fireChanged({ id: 7, state: { current: "interrupted" } } as chrome.downloads.DownloadDelta);
    expect(fake.session.data["form-download:7"]).toBeUndefined();
    await fake.fireChanged({ id: 7 } as chrome.downloads.DownloadDelta);
    expect(fake.calls).toEqual([]);
  });

  it("keeps the job when the browser signals completion before its file metadata is ready", async () => {
    const fake = rig("chrome");
    const downloads = fake.tools.downloads;
    if (downloads === undefined) throw new Error("downloads API missing");
    downloads.search = async () => [];
    await watchForms(fake.tools);
    fake.fireRequest(bodyDetails());
    await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", state: "in_progress" } as chrome.downloads.DownloadItem);
    await fake.fireChanged({ id: 7, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
    expect(fake.session.data["form-download:7"]).toBeDefined();
    expect(fake.calls).toEqual([]);
  });

  it("restores a stored job directly from a completion event", async () => {
    const session = memorySession({ "form-download:7": { key: "form-key", private: false } });
    const fake = rig("chrome", true, session);
    await watchForms(fake.tools);
    await fake.fireChanged({ id: 7, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
    expect(fake.calls).toHaveLength(1);
  });

  it("ignores change events with no matching job, even when storage is absent or fails", async () => {
    for (const storage of ["absent", "failed"] as const) {
      const fake = rig("chrome");
      if (storage === "absent") fake.tools.session = () => undefined;
      else fake.session.area.get = async () => Promise.reject(new Error("storage read failed"));
      await watchForms(fake.tools);
      await fake.fireChanged({ id: 77, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
      expect(fake.calls).toEqual([]);
    }
  });

  it("keeps event listeners safe when browser event details or hashes fail", async () => {
    const fake = rig("chrome");
    await watchForms(fake.tools);
    const badDelta = {} as chrome.downloads.DownloadDelta;
    Object.defineProperty(badDelta, "state", { get: () => { throw new Error("bad browser event"); } });
    await fake.fireChanged(badDelta);

    const digest = vi.spyOn(globalThis.crypto.subtle, "digest").mockRejectedValue(new Error("digest failed"));
    fake.fireRequest(bodyDetails({ requestId: "bad-hash" }));
    await fake.fireCreated({ id: 8, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "in_progress" } as chrome.downloads.DownloadItem);
    expect(fake.calls).toEqual([]);
    digest.mockRestore();
  });

  it("imports completion through memory when session storage is absent or broken", async () => {
    for (const sessionMode of ["absent", "broken"] as const) {
      const fake = rig("chrome");
      if (sessionMode === "absent") fake.tools.session = () => undefined;
      else fake.tools.session = () => {
        throw new Error("storage unavailable");
      };
      await watchForms(fake.tools);
      fake.fireRequest(bodyDetails());
      await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "in_progress" } as chrome.downloads.DownloadItem);
      await fake.fireChanged({ id: 7, state: { current: "complete" } } as chrome.downloads.DownloadDelta);
      await vi.waitFor(() => expect(fake.calls).toHaveLength(1));
    }
  });

  it("leaves browser downloads alone when a finished item is incomplete or the API fails", async () => {
    const incomplete = rig("chrome");
    const incompleteDownloads = incomplete.tools.downloads;
    if (incompleteDownloads === undefined) throw new Error("downloads API missing");
    incompleteDownloads.search = async () => [];
    await watchForms(incomplete.tools);
    incomplete.fireRequest(bodyDetails());
    await incomplete.fireCreated({ id: 7, url: "https://billing.test/invoice", state: "complete" } as chrome.downloads.DownloadItem);
    expect(incomplete.calls).toEqual([]);

    const badSize = rig("chrome");
    const badSizeDownloads = badSize.tools.downloads;
    if (badSizeDownloads === undefined) throw new Error("downloads API missing");
    badSizeDownloads.search = async () => [{ id: 7, url: "https://billing.test/invoice", filename: "invoice.zip", fileSize: -1, state: "complete" } as chrome.downloads.DownloadItem];
    await watchForms(badSize.tools);
    badSize.fireRequest(bodyDetails());
    await badSize.fireCreated({ id: 7, url: "https://billing.test/invoice", state: "complete" } as chrome.downloads.DownloadItem);
    expect(badSize.calls).toEqual([]);

    const brokenApi = rig("chrome");
    brokenApi.tools.call = async () => Promise.reject(new Error("host missing"));
    await watchForms(brokenApi.tools);
    brokenApi.fireRequest(bodyDetails());
    await brokenApi.fireCreated({ id: 7, url: "https://billing.test/invoice", state: "complete" } as chrome.downloads.DownloadItem);
    expect(brokenApi.calls).toEqual([]);
  });

  it("does not import an empty filename or a failed download lookup", async () => {
    for (const search of [
      async () => [{ id: 7, url: "https://billing.test/invoice", filename: "", fileSize: 83, state: "complete" } as chrome.downloads.DownloadItem],
      async () => Promise.reject(new Error("downloads API unavailable")),
    ]) {
      const fake = rig("chrome");
      const downloads = fake.tools.downloads;
      if (downloads === undefined) throw new Error("downloads API missing");
      downloads.search = search;
      await watchForms(fake.tools);
      fake.fireRequest(bodyDetails());
      await fake.fireCreated({ id: 7, url: "https://billing.test/invoice", state: "complete" } as chrome.downloads.DownloadItem);
      expect(fake.calls).toEqual([]);
    }
  });

  it("asks capture policy on Firefox and Chrome form paths, reports misses, and records engine_off", async () => {
    const misses: CaptureMiss[] = [];
    const engineOff: Omit<CaptureMiss, "reason">[] = [];

    const ffSkip = rig("firefox");
    ffSkip.tools.policy = undefined;
    ffSkip.tools.reportMiss = async (miss) => {
      misses.push(miss);
    };
    await watchForms(ffSkip.tools);
    await expect(ffSkip.fireRequest(bodyDetails({ incognito: true }))).resolves.toEqual({});
    expect(ffSkip.calls).toEqual([]);
    expect(misses[0]?.reason).toBe("private");

    const ffKey = rig("firefox");
    ffKey.tools.keyHeld = () => true;
    await watchForms(ffKey.tools);
    await expect(ffKey.fireRequest(bodyDetails())).resolves.toEqual({});

    const ffOffline = rig("firefox");
    ffOffline.tools.call = async () => Promise.reject(new BridgeError("engine.not_started"));
    ffOffline.tools.recordEngineOff = async (miss) => {
      engineOff.push(miss);
    };
    await watchForms(ffOffline.tools);
    await expect(ffOffline.fireRequest(bodyDetails())).resolves.toEqual({});
    expect(engineOff).toHaveLength(1);

    const ffPolicyError = rig("firefox");
    ffPolicyError.tools.policy = async () => Promise.reject(new Error("boom"));
    await watchForms(ffPolicyError.tools);
    await expect(ffPolicyError.fireRequest(bodyDetails())).resolves.toEqual({});

    const chromeSmall = rig("chrome");
    chromeSmall.tools.policy = async () => ({ ...DEFAULT_POLICY, min_bytes: 512_000 });
    chromeSmall.tools.reportMiss = async (miss) => {
      misses.push(miss);
    };
    await watchForms(chromeSmall.tools);
    chromeSmall.fireRequest(bodyDetails());
    await chromeSmall.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "complete" } as chrome.downloads.DownloadItem);
    expect(chromeSmall.calls).toEqual([]);
    expect(misses.at(-1)?.reason).toBe("small");

    const chromeOffline = rig("chrome");
    chromeOffline.tools.call = async () => Promise.reject(new BridgeError("host.missing"));
    chromeOffline.tools.recordEngineOff = async (miss) => {
      engineOff.push(miss);
    };
    await watchForms(chromeOffline.tools);
    chromeOffline.fireRequest(bodyDetails());
    await chromeOffline.fireCreated({ id: 7, url: "https://billing.test/invoice", referrer: "https://billing.test/form", state: "complete" } as chrome.downloads.DownloadItem);
    expect(engineOff).toHaveLength(2);
  });
});
