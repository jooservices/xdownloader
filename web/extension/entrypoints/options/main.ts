import { permissionState, renderOptions, requestPermission } from "../../permissions/options.ts";

declare const __BROWSER__: "chrome" | "edge" | "firefox";

const root = document.querySelector<HTMLDivElement>("#app");
if (root) {
  root.innerHTML = renderOptions(permissionState("proxy" in chrome ? { proxy: chrome.proxy } : {}));
  root.querySelectorAll<HTMLButtonElement>("[data-permission]").forEach((button) => {
    button.addEventListener("click", async () => {
      const permission = button.dataset.permission;
      if (
        permission === "cookies" ||
        permission === "all-sites" ||
        permission === "proxy" ||
        permission === "inline-response"
      ) {
        await requestPermission(
          { request: (details) => chrome.permissions.request(details as chrome.permissions.Permissions) },
          permission,
          __BROWSER__,
        );
      }
    });
  });
}
