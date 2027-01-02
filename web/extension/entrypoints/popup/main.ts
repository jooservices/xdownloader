import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { TAB_MEDIA_QUERY } from "../../media/tabs.ts";
import { PopupDownloads } from "../../popup/PopupDownloads.tsx";
import { PopupMedia } from "../../popup/PopupMedia.tsx";
import { NotCaught } from "./NotCaught.tsx";
import { watchCount } from "./count.ts";
import { showInlineOffer } from "./inline.ts";

watchCount(chrome.storage, document.querySelector<HTMLParagraphElement>("#status"));

const app = document.querySelector<HTMLDivElement>("#app");
const requestedView = new URLSearchParams(window.location.search).get("view");

if (app !== null) {
  const root = createRoot(app);
  if (requestedView === "media") {
    root.render(createElement(PopupMedia));
  } else if (requestedView === "downloads") {
    root.render(createElement(PopupDownloads));
  } else {
    root.render(createElement(NotCaught));
    if (requestedView === null) {
      void chrome.tabs.query({ active: true, currentWindow: true }).then(async (tabs) => {
        const tabId = tabs[0]?.id;
        if (tabId === undefined) return;
        const answer = (await chrome.runtime.sendMessage({ type: TAB_MEDIA_QUERY, tabId }).catch(() => undefined)) as { media?: unknown } | undefined;
        if (Array.isArray(answer?.media) && answer.media.length > 0) {
          root.render(createElement(PopupMedia));
        }
      });
    }
  }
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
