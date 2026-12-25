const status = document.querySelector<HTMLParagraphElement>("#status");
void chrome.storage.local.get(["lastDownloadId", "capturedCount"]).then((state: { lastDownloadId?: unknown; capturedCount?: unknown }) => {
  const { lastDownloadId, capturedCount } = state;
  if (status && typeof lastDownloadId === "number" && typeof capturedCount === "number") {
    status.textContent = `Đã bắt được ${String(capturedCount)} download`;
  }
});

document.querySelector<HTMLButtonElement>("#options")?.addEventListener("click", () => {
  void chrome.runtime.openOptionsPage();
});
