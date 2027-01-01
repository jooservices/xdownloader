import { call } from "../../bridge/port.ts";
import type { CaptureMiss } from "../../capture/policy.ts";
import { watchCount } from "./count.ts";
import { showInlineOffer } from "./inline.ts";
import { showMissed } from "./missed.ts";

watchCount(chrome.storage, document.querySelector<HTMLParagraphElement>("#status"));

const missedList = document.querySelector<HTMLUListElement>("#missed");
if (missedList !== null) {
  void showMissed(
    chrome.storage.session,
    () => call<CaptureMiss[]>("GET", "/captures/missed?minutes=10"),
    missedList,
  );
}

const inlineButton = document.querySelector<HTMLButtonElement>("#inline-offer");
if (inlineButton !== null) {
  void chrome.tabs.query({ active: true, currentWindow: true }).then(async (tabs) => {
    const tabId = tabs[0]?.id;
    await showInlineOffer(chrome.storage.session, tabId, inlineButton, async (url) => {
      const id = await chrome.downloads.download({ url });
      if (tabId !== undefined) await chrome.action.setBadgeText({ tabId, text: "" });
      return id;
    });
  });
}

document.querySelector<HTMLButtonElement>("#options")?.addEventListener("click", () => {
  void chrome.runtime.openOptionsPage();
});
