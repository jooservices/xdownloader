import { languageOf, schemeOf } from "../capture/notice.ts";
import { RESCAN_COMMAND } from "../capture/rescan.ts";
import { answerMenuMessage } from "../capture/menus.ts";
import { askEngineOrigin, relayRescan, relayVerify } from "../capture/relay.ts";
import { hookDrm } from "../media/index.ts";
import { MEDIA_DRM_EVENT, answerTabMediaQuery } from "../media/tabs.ts";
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

// The background and popup ask for links, HTML, images or media of the page, and show notices.
chrome.runtime.onMessage.addListener((message: unknown, _sender, respond) => {
  const mediaAnswer = answerTabMediaQuery(message, document);
  if (mediaAnswer !== undefined) {
    respond(mediaAnswer);
    return;
  }
  answerMenuMessage(message, document, respond);
});

if (typeof navigator.requestMediaKeySystemAccess === "function") {
  hookDrm(navigator as unknown as Parameters<typeof hookDrm>[0], () => {
    void chrome.runtime.sendMessage({ type: MEDIA_DRM_EVENT }).catch(() => undefined);
  });
}

relay();
rescanRelay();
boot();
