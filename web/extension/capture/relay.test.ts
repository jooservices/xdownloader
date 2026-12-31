import { expect, test, vi } from "vitest";
import { VERIFY_COMMAND } from "./challenge.ts";
import { EXTENSION_CHANNEL, PAGE_CHANNEL, relayVerify, verifyRequest } from "./relay.ts";

function setup() {
  let listener: (event: { source: unknown; data: unknown }) => void = () => undefined;
  const page = {
    addEventListener: vi.fn((_name: string, fn: typeof listener) => void (listener = fn)),
    postMessage: vi.fn(),
    location: { origin: "http://127.0.0.1:18500" },
  };
  const send = vi.fn();
  relayVerify({ page: page as never, send });
  const hear = (data: unknown, source: unknown = page) => listener({ source, data });
  return { page, send, hear };
}

test("verifyRequest takes only the command of the page with a download id", () => {
  expect(verifyRequest({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" })).toBe("dl_1");
  expect(verifyRequest({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: 3 })).toBeNull();
  expect(verifyRequest({ channel: PAGE_CHANNEL, type: "x", downloadId: "dl_1" })).toBeNull();
  expect(verifyRequest({ channel: "other", type: VERIFY_COMMAND, downloadId: "dl_1" })).toBeNull();
  expect(verifyRequest(null)).toBeNull();
});

test("a press of the page goes to the background and is acknowledged to the page", () => {
  const { page, send, hear } = setup();
  hear({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" });
  expect(send).toHaveBeenCalledWith({ type: VERIFY_COMMAND, downloadId: "dl_1" });
  expect(page.postMessage).toHaveBeenCalledWith(
    { channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" },
    "http://127.0.0.1:18500",
  );
});

test("a message from another window or of another kind is ignored", () => {
  const { page, send, hear } = setup();
  hear({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" }, {});
  hear({ channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" });
  expect(send).not.toHaveBeenCalled();
  expect(page.postMessage).not.toHaveBeenCalled();
});
