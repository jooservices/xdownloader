import { expect, test, vi } from "vitest";
import { RESCAN_COMMAND, askToRescan } from "./rescan.ts";
import { PAGE_CHANNEL } from "./verify.ts";

test("it posts the page link to its own page on the page channel", () => {
  const post = vi.spyOn(window, "postMessage");
  askToRescan("https://example.com/list");
  expect(post).toHaveBeenCalledWith({ channel: PAGE_CHANNEL, type: RESCAN_COMMAND, pageUrl: "https://example.com/list" }, window.location.origin);
  post.mockRestore();
});
