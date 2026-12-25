import { browser } from "wxt/browser";

const status = document.querySelector<HTMLParagraphElement>("#status");
void browser.storage.local.get(["lastDownloadId", "capturedCount"]).then((state: { lastDownloadId?: unknown; capturedCount?: unknown }) => {
  const { lastDownloadId, capturedCount } = state;
  if (status && typeof lastDownloadId === "number" && typeof capturedCount === "number") {
    status.textContent = `Đã bắt được ${String(capturedCount)} download`;
  }
});

document.querySelector<HTMLButtonElement>("#options")?.addEventListener("click", () => {
  void browser.runtime.openOptionsPage();
});
