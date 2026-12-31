import { watchCount } from "./count.ts";
import { showInlineOffer } from "./inline.ts";

watchCount(chrome.storage, document.querySelector<HTMLParagraphElement>("#status"));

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
