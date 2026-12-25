import { browser as webExtension } from "wxt/browser";
import { permissionState, renderOptions, requestPermission } from "../../permissions/options.ts";

const root = document.querySelector<HTMLDivElement>("#app");
if (root) {
  root.innerHTML = renderOptions(permissionState("proxy" in webExtension ? { proxy: webExtension.proxy } : {}));
  root.querySelectorAll<HTMLButtonElement>("[data-permission]").forEach((button) => {
    button.addEventListener("click", async () => {
      const permission = button.dataset.permission;
      if (permission === "cookies" || permission === "all-sites" || permission === "proxy") {
        await requestPermission(webExtension.permissions, permission);
      }
    });
  });
}
