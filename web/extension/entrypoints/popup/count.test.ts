// @vitest-environment happy-dom
import { describe, expect, it } from "vitest";
import { watchCount, type CountStorage } from "./count.ts";

const pending: Promise<unknown>[] = [];

function storage(initial: Record<string, unknown>) {
  let state = initial;
  let changed: ((changes: Record<string, unknown>, area: string) => void) | undefined;
  const fake: CountStorage = {
    local: { get: () => (pending.push(Promise.resolve(state)), pending[pending.length - 1] as Promise<Record<string, unknown>>) },
    onChanged: { addListener: (callback) => void (changed = callback) },
  };
  return {
    fake,
    store(next: Record<string, unknown>, area = "local", changes: Record<string, unknown> = { capturedCount: {} }) {
      state = next;
      changed?.(changes, area);
    },
  };
}

/** Waits for every read that was started, and for what follows it. */
async function settle(): Promise<void> {
  await Promise.all(pending.splice(0));
  await Promise.resolve();
}

describe("the count of the popup", () => {
  it("shows the stored count and the new one when the worker stores it later", async () => {
    const status = document.createElement("p");
    status.textContent = "none";
    const world = storage({});
    watchCount(world.fake, status);
    await settle();
    expect(status.textContent).toBe("none");
    world.store({ lastDownloadId: 3, capturedCount: 1 });
    await settle();
    expect(status.textContent).toBe("Đã bắt được 1 download");
    world.store({ lastDownloadId: 4, capturedCount: 2 });
    await settle();
    expect(status.textContent).toBe("Đã bắt được 2 download");
  });

  it("ignores other areas and other keys", async () => {
    const status = document.createElement("p");
    status.textContent = "none";
    const world = storage({});
    watchCount(world.fake, status);
    world.store({ lastDownloadId: 3, capturedCount: 1 }, "sync");
    world.store({ lastDownloadId: 3, capturedCount: 1 }, "local", { other: {} });
    await settle();
    expect(status.textContent).toBe("none");
  });

  it("shows nothing when the count is not a number", async () => {
    const status = document.createElement("p");
    status.textContent = "none";
    watchCount(storage({ lastDownloadId: 1, capturedCount: "x" }).fake, status);
    await settle();
    expect(status.textContent).toBe("none");
  });

  it("does nothing without a place to show it", () => {
    const world = storage({});
    watchCount(world.fake, null);
    expect(() => world.store({ capturedCount: 1 })).not.toThrow();
  });
});
