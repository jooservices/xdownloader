import { inlineOfferKey, type InlineOffer } from "../../capture/inline.ts";

export interface InlineOfferStore {
  get(key: string): Promise<Record<string, unknown>>;
  remove(key: string): Promise<void>;
}

function readOffer(value: unknown, tabId: number): InlineOffer | null {
  if (typeof value !== "object" || value === null) return null;
  const offer = value as Partial<InlineOffer>;
  if (offer.tabId !== tabId || typeof offer.url !== "string" || typeof offer.type !== "string") return null;
  try {
    const url = new URL(offer.url);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
  } catch {
    return null;
  }
  return { tabId, url: offer.url, type: offer.type };
}

async function take(store: InlineOfferStore, offer: InlineOffer, download: (url: string) => Promise<number>): Promise<boolean> {
  try {
    await download(offer.url);
    await store.remove(inlineOfferKey(offer.tabId));
    return true;
  } catch {
    return false;
  }
}

/** Shows the active tab's response offer and starts the normal browser handoff on one press. */
export async function showInlineOffer(
  store: InlineOfferStore,
  tabId: number | undefined,
  button: HTMLButtonElement,
  download: (url: string) => Promise<number>,
): Promise<void> {
  button.hidden = true;
  if (tabId === undefined) return;
  let stored: Record<string, unknown>;
  try {
    stored = await store.get(inlineOfferKey(tabId));
  } catch {
    return;
  }
  const offer = readOffer(stored[inlineOfferKey(tabId)], tabId);
  if (offer === null) return;
  button.textContent = "Tải bằng app";
  button.hidden = false;
  button.addEventListener("click", () => {
    button.disabled = true;
    void take(store, offer, download).then((started) => {
      if (started) button.hidden = true;
      else button.disabled = false;
    });
  });
}
