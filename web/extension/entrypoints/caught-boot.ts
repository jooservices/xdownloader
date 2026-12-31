import { languageOf, schemeOf } from "../capture/notice.ts";
import { askEngineOrigin, relayVerify } from "../capture/relay.ts";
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

relay();
boot();
