import { expect, test, vi } from "vitest";
import { VERIFY_COMMAND } from "./challenge.ts";
import { ENGINE_ORIGIN_QUERY, EXTENSION_CHANNEL, PAGE_CHANNEL, answerEngineOrigin, askEngineOrigin, relayRescan, relayVerify, rescanRequest, showResolution, verifyRequest } from "./relay.ts";
import { RESCAN_COMMAND } from "./rescan.ts";

const ENGINE = "http://127.0.0.1:17480";

function setup(origin: string = ENGINE, engine: string | null = ENGINE) {
  let listener: (event: { source: unknown; data: unknown }) => void = () => undefined;
  const page = {
    addEventListener: vi.fn((_name: string, fn: typeof listener) => void (listener = fn)),
    postMessage: vi.fn(),
    location: { origin },
  };
  const send = vi.fn();
  const engineOrigin = vi.fn(() => Promise.resolve(engine ?? undefined));
  relayVerify({ page: page as never, send, engineOrigin });
  const hear = async (data: unknown, source: unknown = page) => {
    listener({ source, data });
    await new Promise((resolve) => setTimeout(resolve, 0));
  };
  return { page, send, engineOrigin, hear };
}

const PRESS = { channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" };

test("verifyRequest takes only the command of the page with a download id", () => {
  expect(verifyRequest({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" })).toBe("dl_1");
  expect(verifyRequest({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: 3 })).toBeNull();
  expect(verifyRequest({ channel: PAGE_CHANNEL, type: "x", downloadId: "dl_1" })).toBeNull();
  expect(verifyRequest({ channel: "other", type: VERIFY_COMMAND, downloadId: "dl_1" })).toBeNull();
  expect(verifyRequest(null)).toBeNull();
});

test("a press of the engine's own page goes to the background and is acknowledged to the page", async () => {
  const { page, send, engineOrigin, hear } = setup();
  await hear(PRESS);
  expect(engineOrigin).toHaveBeenCalledTimes(1);
  expect(send).toHaveBeenCalledTimes(1);
  expect(send).toHaveBeenCalledWith({ type: VERIFY_COMMAND, downloadId: "dl_1" });
  expect(page.postMessage).toHaveBeenCalledWith({ channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" }, ENGINE);
});

test("a page of another origin gets no answer and nothing is sent (AC1)", async () => {
  const { page, send, hear } = setup("https://evil.example");
  await hear(PRESS);
  expect(send).not.toHaveBeenCalled();
  expect(page.postMessage).not.toHaveBeenCalled();
});

test("nothing is sent or acknowledged while the engine origin is unknown", async () => {
  const { page, send, hear } = setup(ENGINE, null);
  await hear(PRESS);
  expect(send).not.toHaveBeenCalled();
  expect(page.postMessage).not.toHaveBeenCalled();
});

test("a message from another window or of another kind is ignored without asking the engine origin", async () => {
  const { page, send, engineOrigin, hear } = setup();
  await hear(PRESS, {});
  await hear({ ...PRESS, channel: EXTENSION_CHANNEL });
  expect(engineOrigin).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
  expect(page.postMessage).not.toHaveBeenCalled();
});

test("answerEngineOrigin answers only the engine origin question", () => {
  const respond = vi.fn();
  expect(answerEngineOrigin({ type: ENGINE_ORIGIN_QUERY }, () => ENGINE, respond)).toBe(true);
  expect(respond).toHaveBeenCalledWith({ origin: ENGINE });
  const none = vi.fn();
  expect(answerEngineOrigin({ type: ENGINE_ORIGIN_QUERY }, () => undefined, none)).toBe(true);
  expect(none).toHaveBeenCalledWith({ origin: undefined });
  const other = vi.fn();
  expect(answerEngineOrigin({ type: VERIFY_COMMAND }, () => ENGINE, other)).toBe(false);
  expect(answerEngineOrigin(null, () => ENGINE, other)).toBe(false);
  expect(other).not.toHaveBeenCalled();
});

test("askEngineOrigin reads the answer and treats a failure or a bad answer as unknown", async () => {
  expect(await askEngineOrigin(() => Promise.resolve({ origin: ENGINE }))).toBe(ENGINE);
  expect(await askEngineOrigin(() => Promise.resolve({ origin: 3 }))).toBeUndefined();
  expect(await askEngineOrigin(() => Promise.resolve(undefined))).toBeUndefined();
  expect(await askEngineOrigin(() => Promise.reject(new Error("no receiver")))).toBeUndefined();
});

const PAGE_LINK = "https://shop.example/list";
const ASK = { channel: PAGE_CHANNEL, type: RESCAN_COMMAND, pageUrl: PAGE_LINK };

function rescanSetup(origin: string = ENGINE, engine: string | null = ENGINE, answer: string | null = "res_2", stopped: "end" | "limit" = "end") {
  let listener: (event: { source: unknown; data: unknown }) => void = () => undefined;
  const assign = vi.fn();
  const page = {
    addEventListener: vi.fn((_name: string, fn: typeof listener) => void (listener = fn)),
    postMessage: vi.fn(),
    location: { origin, href: `${origin}/downloads/add/files?id=res_1`, assign },
  };
  const rescan = vi.fn(() => Promise.resolve(answer === null ? undefined : { id: answer, stopped }));
  relayRescan({ page: page as never, engineOrigin: () => Promise.resolve(engine ?? undefined), rescan });
  const hear = async (data: unknown, source: unknown = page) => {
    listener({ source, data });
    await new Promise((resolve) => setTimeout(resolve, 0));
  };
  return { page, rescan, assign, hear };
}

test("rescanRequest takes only the rescan command of the page with a page link", () => {
  expect(rescanRequest(ASK)).toBe(PAGE_LINK);
  expect(rescanRequest({ ...ASK, pageUrl: 3 })).toBeNull();
  expect(rescanRequest({ ...ASK, type: "x" })).toBeNull();
  expect(rescanRequest({ ...ASK, channel: "other" })).toBeNull();
  expect(rescanRequest(null)).toBeNull();
});

test("showResolution keeps the address of V24 and changes only the id", () => {
  expect(showResolution(`${ENGINE}/downloads/add/files?id=res_1&x=1`, "res_2")).toBe(`${ENGINE}/downloads/add/files?id=res_2&x=1`);
});

test("a rescan request of the engine's own page goes to the background and V24 opens on the new resolution", async () => {
  const { rescan, assign, hear } = rescanSetup();
  await hear(ASK);
  expect(rescan).toHaveBeenCalledWith(PAGE_LINK);
  expect(assign).toHaveBeenCalledWith(`${ENGINE}/downloads/add/files?id=res_2`);
});

test("a rescan request from a foreign origin sends nothing (AC2)", async () => {
  const { rescan, assign, hear } = rescanSetup("https://evil.example");
  await hear(ASK);
  expect(rescan).not.toHaveBeenCalled();
  expect(assign).not.toHaveBeenCalled();
});

test("a rescan request is not served while the engine origin is unknown", async () => {
  const { rescan, hear } = rescanSetup(ENGINE, null);
  await hear(ASK);
  expect(rescan).not.toHaveBeenCalled();
});

test("a rescan request from another window or of another kind is ignored", async () => {
  const { rescan, hear } = rescanSetup();
  await hear(ASK, {});
  await hear({ ...ASK, type: VERIFY_COMMAND });
  expect(rescan).not.toHaveBeenCalled();
});

test("V24 stays where it is when the page could not be scanned again", async () => {
  const { rescan, assign, hear } = rescanSetup(ENGINE, ENGINE, null);
  await hear(ASK);
  expect(rescan).toHaveBeenCalledTimes(1);
  expect(assign).not.toHaveBeenCalled();
});

test("showResolution marks the address when the scroll stopped at the limit, and only then", () => {
  expect(showResolution(`${ENGINE}/downloads/add/files?id=res_1`, "res_2", "limit")).toBe(`${ENGINE}/downloads/add/files?id=res_2&stopped=limit`);
  expect(showResolution(`${ENGINE}/downloads/add/files?id=res_1&stopped=limit`, "res_2", "end")).toBe(`${ENGINE}/downloads/add/files?id=res_2`);
});

test("V24 opens with the limit mark when the scroll stopped at the limit (AC2)", async () => {
  const { assign, hear } = rescanSetup(ENGINE, ENGINE, "res_2", "limit");
  await hear(ASK);
  expect(assign).toHaveBeenCalledWith(`${ENGINE}/downloads/add/files?id=res_2&stopped=limit`);
});
