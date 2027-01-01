import { languageOf, schemeOf } from "../capture/notice.ts";
import { RESCAN_COMMAND } from "../capture/rescan.ts";
import { answerMenuMessage } from "../capture/menus.ts";
import { askEngineOrigin, relayRescan, relayVerify } from "../capture/relay.ts";
import { startCaught, type NoticeEnv } from "./caught.content.tsx";

function pageEnv(): NoticeEnv {
  const dark = window.matchMedia("(prefers-color-scheme: dark)").matches;
  return {
    language: languageOf(navigator.language || "vi"),
    scheme: schemeOf(dark),
    href: window.location.href,
    now: () => Date.now(),
  };
}

function boot(): void {
  if (window.top !== window) return;
  try {
    startCaught(chrome.runtime.connect({ name: "caught" }), pageEnv(), document);
  } catch {
    // The page still loads when the worker is gone.
  }
}

function relay(): void {
  relayVerify({
    page: window,
    send: (message) => void chrome.runtime.sendMessage(message),
    engineOrigin: () => askEngineOrigin((message) => chrome.runtime.sendMessage(message)),
  });
}

function rescanRelay(): void {
  relayRescan({
    page: window,
    engineOrigin: () => askEngineOrigin((message) => chrome.runtime.sendMessage(message)),
    rescan: async (pageUrl) => {
      const answer = (await chrome.runtime.sendMessage({ type: RESCAN_COMMAND, pageUrl }).catch(() => undefined)) as { id?: unknown; stopped?: unknown } | undefined;
      return typeof answer?.id === "string" ? { id: answer.id, stopped: answer.stopped === "limit" ? "limit" : "end" } : undefined;
    },
  });
}

// The background asks for the links of the selection and the HTML of the page, and shows notices.
chrome.runtime.onMessage.addListener((message: unknown, _sender, respond) => {
  answerMenuMessage(message, document, respond);
});

relay();
rescanRelay();
boot();
