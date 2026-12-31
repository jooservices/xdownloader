// @vitest-environment happy-dom
import { describe, expect, it, vi } from "vitest";
import { showInlineOffer, type InlineOfferStore } from "./inline.ts";
import { inlineOfferKey } from "../../capture/inline.ts";

function store(initial: Record<string, unknown> = {}) {
  const data = { ...initial };
  const api: InlineOfferStore = {
    get: async (key) => key in data ? { [key]: data[key] } : {},
    remove: async (key) => { delete data[key]; },
  };
  return { api, data };
}

describe("the inline media offer in the extension popup", () => {
  it("shows no offer for a tab without a top-level inline response", async () => {
    const button = document.createElement("button");
    const world = store();
    await showInlineOffer(world.api, 8, button, vi.fn(async () => 1));
    expect(button.hidden).toBe(true);
  });

  it("offers a PDF and the user's one press starts the browser download", async () => {
    const button = document.createElement("button");
    const key = inlineOfferKey(8);
    const world = store({ [key]: { tabId: 8, url: "https://files.test/manual.pdf", type: "application/pdf" } });
    const download = vi.fn(async () => 31);
    await showInlineOffer(world.api, 8, button, download);
    expect(button.hidden).toBe(false);
    expect(button.textContent).toBe("Tải bằng app");
    button.click();
    button.click();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(download).toHaveBeenCalledTimes(1);
    expect(download).toHaveBeenCalledWith("https://files.test/manual.pdf");
    expect(world.data[key]).toBeUndefined();
    expect(button.hidden).toBe(true);
  });

  it("keeps the offer when the browser refuses to start the download", async () => {
    const button = document.createElement("button");
    const key = inlineOfferKey(8);
    const world = store({ [key]: { tabId: 8, url: "https://files.test/manual.pdf", type: "application/pdf" } });
    const download = vi.fn(async () => Promise.reject(new Error("downloads unavailable")));
    await showInlineOffer(world.api, 8, button, download);
    button.click();
    await Promise.resolve();
    await Promise.resolve();
    expect(world.data[key]).toBeDefined();
    expect(button.hidden).toBe(false);
  });

  it("ignores a malformed offer and a storage read that fails", async () => {
    const button = document.createElement("button");
    const key = inlineOfferKey(8);
    const download = vi.fn(async () => 1);
    for (const bad of [null, "text", { tabId: 9, url: "https://files.test/a.pdf", type: "application/pdf" }, { tabId: 8, url: "file:///a.pdf", type: "application/pdf" }, { tabId: 8, url: "not a URL", type: "application/pdf" }]) {
      await showInlineOffer(store({ [key]: bad }).api, 8, button, download);
      expect(button.hidden).toBe(true);
    }
    const broken: InlineOfferStore = {
      get: async () => Promise.reject(new Error("storage unavailable")),
      remove: async () => undefined,
    };
    await showInlineOffer(broken, 8, button, download);
    expect(button.hidden).toBe(true);
    await showInlineOffer(store().api, undefined, button, download);
    expect(button.hidden).toBe(true);
    expect(download).not.toHaveBeenCalled();
  });
});
