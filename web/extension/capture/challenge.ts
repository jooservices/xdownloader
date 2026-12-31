import type { Header } from "./context.ts";

/** The hold code of a download that waits for a person to pass a human check. */
export const HUMAN_CHECK = "source.human_check";
/** The module event of the engine when it holds a download for a human check. */
export const HELD_EVENT = "capture.human_check";
/** The command that asks the extension to open the check page of a held download. */
export const VERIFY_COMMAND = "verify-human-check";

/** What the extension needs of a held download. */
export interface Held {
  id: string;
  url: string;
  name: string;
  page_url: string | null;
  hold: { code: string } | null;
}

/** How a check ended: passed, page closed, or the engine refused the new request. */
export type Outcome = "released" | "closed" | "failed";

/** What the check needs of the browser and of the engine. */
export interface ChallengeTools {
  call<T>(method: string, path: string, body?: unknown): Promise<T>;
  openTab(url: string): Promise<number | null>;
  /** True while the page of the tab still shows a check. */
  stillChecks(tabId: number): Promise<boolean>;
  /** The cookies and headers of the browser for the link, as the capture reads them. */
  headersFor(url: string): Promise<Header[]>;
  onLoaded(listener: (tabId: number) => void): () => void;
  onClosed(listener: (tabId: number) => void): () => void;
}

/** True for a download that the engine holds until a person passes the check. */
export function needsCheck(download: Pick<Held, "hold">): boolean {
  return download.hold?.code === HUMAN_CHECK;
}

async function release(download: Held, tools: ChallengeTools): Promise<Outcome> {
  try {
    const headers = await tools.headersFor(download.url);
    await tools.call("PATCH", `/downloads/${encodeURIComponent(download.id)}`, {
      headers,
      desired_state: "running",
    });
    return "released";
  } catch {
    return "failed";
  }
}

/**
 * Opens the link in a tab. When the tab shows no check any more, the cookies are read and sent
 * with `PATCH /downloads/{id}`, which clears the hold. Closing the tab first changes nothing:
 * the download stays held with `source.human_check`. Nothing here solves the check.
 */
export async function verify(download: Held, tools: ChallengeTools): Promise<Outcome> {
  const tab = await tools.openTab(download.url);
  if (tab === null) return "failed";
  return new Promise<Outcome>((resolve) => {
    let checking = false;
    const finish = (outcome: Outcome): void => {
      stopLoaded();
      stopClosed();
      resolve(outcome);
    };
    const stopLoaded = tools.onLoaded((id) => {
      if (id !== tab || checking) return;
      checking = true;
      void tools
        .stillChecks(tab)
        .catch(() => true)
        .then(async (still) => {
          checking = false;
          if (!still) finish(await release(download, tools));
        });
    });
    const stopClosed = tools.onClosed((id) => {
      if (id === tab) finish("closed");
    });
  });
}

/** The engine's own wire shape of a module event that names a held download. */
export function heldDownloadOf(event: unknown): string | null {
  if (typeof event !== "object" || event === null) return null;
  const row = event as { kind?: unknown; name?: unknown; data?: { download_id?: unknown } };
  if (row.kind !== "module" || row.name !== HELD_EVENT) return null;
  const id = row.data?.download_id;
  return typeof id === "string" ? id : null;
}

/** Tells the engine's list of misses that a link waits for a person, with the reason human_check. */
export async function reportMiss(
  download: Held,
  call: ChallengeTools["call"],
  now: () => Date = () => new Date(),
): Promise<void> {
  await call("POST", "/captures/missed", {
    at: now().toISOString(),
    link: download.url,
    page: download.page_url ?? "",
    name: download.name,
    site: new URL(download.url).host,
    reason: "human_check",
  });
}
