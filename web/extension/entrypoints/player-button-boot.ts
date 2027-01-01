import { languageOf, schemeOf } from "../capture/notice.ts";
import { startPlayerButtons } from "./player-button.content.tsx";

function boot(): void {
  if (window.top !== window) return;
  try {
    const dark = window.matchMedia("(prefers-color-scheme: dark)").matches;
    startPlayerButtons(
      {
        language: languageOf(navigator.language || "vi"),
        scheme: schemeOf(dark),
        href: window.location.href,
        sendMessage: (message) => chrome.runtime.sendMessage(message),
      },
      document,
      window,
    );
  } catch {
    // The page still loads cleanly if the extension runtime is unavailable.
  }
}

boot();
