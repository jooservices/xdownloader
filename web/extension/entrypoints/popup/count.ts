/** The part of `chrome.storage` that the popup uses. */
export interface CountStorage {
  local: { get(keys: string[]): Promise<Record<string, unknown>> };
  onChanged: { addListener(callback: (changes: Record<string, unknown>, area: string) => void): void };
}

function show(status: HTMLElement, state: Record<string, unknown>): void {
  const { lastDownloadId, capturedCount } = state;
  if (typeof lastDownloadId === "number" && typeof capturedCount === "number") {
    status.textContent = `Đã bắt được ${String(capturedCount)} download`;
  }
}

/** Shows the count now and again every time the worker stores a new one. */
export function watchCount(storage: CountStorage, status: HTMLElement | null): void {
  if (status === null) return;
  const read = (): void => void storage.local.get(["lastDownloadId", "capturedCount"]).then((state) => show(status, state));
  read();
  storage.onChanged.addListener((changes, area) => {
    if (area === "local" && "capturedCount" in changes) read();
  });
}
