import type { BrowserContext, Worker } from "@playwright/test";

// Playwright reports a service worker as soon as it exists, before its script has run. A download that starts before the script has
// added its listener is never seen by the extension, so a test waits for the listener the capture depends on before it clicks.
async function listening(worker: Worker): Promise<void> {
  await worker.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const check = (): void => {
          if (chrome.downloads.onCreated.hasListeners()) resolve();
          else setTimeout(check, 10);
        };
        check();
      }),
  );
}

/** The extension's service worker, once it is listening for downloads. */
export async function readyWorker(context: BrowserContext): Promise<Worker> {
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  await listening(worker);
  return worker;
}
