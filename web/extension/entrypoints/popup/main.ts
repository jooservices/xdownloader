import { watchCount } from "./count.ts";

watchCount(chrome.storage, document.querySelector<HTMLParagraphElement>("#status"));

document.querySelector<HTMLButtonElement>("#options")?.addEventListener("click", () => {
  void chrome.runtime.openOptionsPage();
});
