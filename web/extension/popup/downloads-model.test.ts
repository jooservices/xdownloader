import { describe, expect, it } from "vitest";
import { MAX_ROWS, asDownloads, asSpeed, modeOf, percentOf, speedText, type PopupDownload } from "./downloads-model.ts";

const row = (id: string, extra: Record<string, unknown> = {}) => ({ id, name: `file-${id}`, state: "running", done: 50, size: 100, desired_state: "running", ...extra });
const item = (extra: Partial<PopupDownload> = {}): PopupDownload => ({ id: "a", name: "a", state: "running", done: 50, size: 100, desired: "running", ...extra });

describe("downloads of the popup", () => {
  it("reads the rows of an answer and leaves out a row it cannot read", () => {
    expect(asDownloads(null)).toEqual([]);
    expect(asDownloads({})).toEqual([]);
    expect(asDownloads({ items: "x" })).toEqual([]);
    expect(asDownloads({ items: [row("a"), null, row("b", { id: 3 }), row("c", { name: 1 }), row("d", { state: 1 }), row("e", { done: "x" }), row("f", { size: "x" }), row("g", { desired_state: "held" })] })).toEqual([item({ id: "a", name: "file-a" })]);
    expect(asDownloads({ items: [row("a", { size: null, desired_state: "paused" })] })).toEqual([item({ id: "a", name: "file-a", size: null, desired: "paused" })]);
  });

  it("shows at most five rows", () => {
    expect(MAX_ROWS).toBe(5);
    expect(asDownloads({ items: Array.from({ length: 9 }, (_, at) => row(String(at))) })).toHaveLength(5);
  });

  it("reads the total speed, and a speed it cannot read is unknown, not zero", () => {
    expect(asSpeed({ bytes_per_sec: 80_100_000 })).toBe(80_100_000);
    expect(asSpeed({ bytes_per_sec: 0 })).toBe(0);
    expect(asSpeed({ bytes_per_sec: -1 })).toBeNull();
    expect(asSpeed({ bytes_per_sec: "1" })).toBeNull();
    expect(asSpeed(null)).toBeNull();
  });

  it("is running while a file is asked to run, paused when all are paused, idle with none", () => {
    expect(modeOf([])).toBe("idle");
    expect(modeOf([item({ desired: "paused" }), item()])).toBe("running");
    expect(modeOf([item({ desired: "paused" })])).toBe("paused");
  });

  it("writes a whole percent that stops at 100 and is unknown without a size", () => {
    expect(percentOf(item())).toBe(50);
    expect(percentOf(item({ done: 500 }))).toBe(100);
    expect(percentOf(item({ size: null }))).toBeNull();
    expect(percentOf(item({ size: 0 }))).toBeNull();
  });

  it("writes the speed as the app does, in both languages", () => {
    expect(speedText(80_100_000, "vi")).toBe("80,1 MB/s");
    expect(speedText(80_100_000, "en")).toBe("80.1 MB/s");
  });
});
