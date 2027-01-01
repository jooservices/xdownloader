import { mountOptions } from "../../permissions/options.ts";

declare const __BROWSER__: "chrome" | "edge" | "firefox";

const root = document.querySelector<HTMLDivElement>("#app");
if (root) {
  void mountOptions(
    root,
    "proxy" in chrome ? { proxy: chrome.proxy } : {},
    {
      contains: (details) => chrome.permissions.contains(details as chrome.permissions.Permissions),
      request: (details) => chrome.permissions.request(details as chrome.permissions.Permissions),
      remove: (details) => chrome.permissions.remove(details as chrome.permissions.Permissions),
    },
    __BROWSER__,
  );
}
