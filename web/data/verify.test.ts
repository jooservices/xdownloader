import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ANSWER_MS, EXTENSION_CHANNEL, PAGE_CHANNEL, VERIFY_COMMAND, askToVerify } from "./verify.ts";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

function answer(data: unknown, source: MessageEventSource | null = window): void {
  window.dispatchEvent(new MessageEvent("message", { data, source }));
}

test("it posts the command of the download to its own page", () => {
  const post = vi.spyOn(window, "postMessage");
  void askToVerify("dl_1");
  expect(post).toHaveBeenCalledWith({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" }, window.location.origin);
  post.mockRestore();
});

test("the answer of the extension for the same download says it was opened", async () => {
  const asked = askToVerify("dl_1");
  answer({ channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" });
  await expect(asked).resolves.toBe("opened");
});

test("no answer in time says that no extension is connected", async () => {
  const asked = askToVerify("dl_1");
  await vi.advanceTimersByTimeAsync(ANSWER_MS);
  await expect(asked).resolves.toBe("no_extension");
});

test("other messages are not an answer: another download, another sender, another shape", async () => {
  const asked = askToVerify("dl_1", 100);
  answer({ channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_2" });
  answer({ channel: EXTENSION_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" }, null);
  answer({ channel: PAGE_CHANNEL, type: VERIFY_COMMAND, downloadId: "dl_1" });
  answer({ channel: EXTENSION_CHANNEL, type: "other", downloadId: "dl_1" });
  answer(null);
  await vi.advanceTimersByTimeAsync(100);
  await expect(asked).resolves.toBe("no_extension");
});

test("after the end it listens no more", async () => {
  const off = vi.spyOn(window, "removeEventListener");
  const asked = askToVerify("dl_1", 10);
  await vi.advanceTimersByTimeAsync(10);
  await asked;
  expect(off).toHaveBeenCalledWith("message", expect.any(Function));
  off.mockRestore();
});
