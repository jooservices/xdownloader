import { languageOf, sampleFacts, schemeOf } from "../capture/notice.ts";
import { startCaught, type PageLink } from "./caught.content.tsx";

declare global {
  interface Window {
    __xdlShadow?: ShadowRoot;
  }
}

class PreviewPort implements PageLink {
  private readonly messages: Array<(message: unknown) => void> = [];
  private readonly ends: Array<() => void> = [];

  constructor(private readonly queued: unknown[]) {}

  postMessage(message: unknown): void {
    const row = message as { type?: string; downloadId?: string };
    if (row.type === "ready") {
      for (const item of this.queued) this.say(item);
      return;
    }
    if (row.type === "view" || row.type === "browser") {
      document.documentElement.dataset[row.type] = row.downloadId ?? "";
    }
  }

  onMessage = { addListener: (callback: (message: unknown) => void): void => { this.messages.push(callback); } };

  onDisconnect = { addListener: (callback: () => void): void => { this.ends.push(callback); } };

  say(message: unknown): void {
    for (const callback of this.messages) callback(message);
  }
}

const params = new URLSearchParams(window.location.search);
const stay = params.get("stay") === "1";
const notice = { ...sampleFacts(), shownAt: stay ? Date.now() + 60_000 : Date.now() };
const queued: unknown[] = [{ type: "show", notice }];
if (params.get("lost") === "1") queued.push({ type: "health", unreachable: true });

const port = new PreviewPort(queued);
window.__xdlShadow = startCaught(
  port,
  {
    language: languageOf(params.get("lang") ?? "vi"),
    scheme: schemeOf(params.get("scheme") === "dark"),
    href: window.location.href,
    now: () => Date.now(),
  },
  document,
);
