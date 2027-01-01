import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { BridgeError } from "../bridge/port.ts";
import {
  DEFAULT_POLICY,
  ENGINE_OFF_STORAGE_KEY,
  MAX_MISSED,
  POLICY_CHANGED_EVENT,
  POLICY_STORAGE_KEY,
  buildMiss,
  createPolicyStore,
  decide,
  hiddenButtonSite,
  isCapturePolicy,
  isEngineOffError,
  modifierHeld,
  onSite,
  policyFromEvent,
  siteOf,
  type CaptureMiss,
  type CapturePolicy,
  type CaptureRule,
  type Decision,
  type Policy,
  type PolicyStorageArea,
  type Reason,
  type Seen,
} from "./policy.ts";

const here = dirname(fileURLToPath(import.meta.url));
const csvPath = resolve(here, "../../../engine/features/capture/tests/policy.csv");

function parseBool(raw: string): boolean {
  if (raw === "true") return true;
  if (raw === "false") return false;
  throw new Error(`unexpected bool in policy.csv: ${raw}`);
}

function parseList(raw: string): string[] {
  return raw === "" ? [] : raw.split(";");
}

function parseRules(raw: string): CaptureRule[] {
  if (raw === "") return [];
  return raw.split(";").map((entry) => {
    const parts = entry.split("=");
    if (parts.length !== 4) throw new Error(`bad site_rule: ${entry}`);
    return {
      site: parts[0]!,
      types: parts[1] === "" ? [] : parts[1]!.split("+"),
      min_bytes: Number(parts[2]),
      take_inline: parseBool(parts[3]!),
    };
  });
}

function parseExpected(raw: string): Decision {
  return raw === "take" ? { kind: "take" } : { kind: "leave", reason: raw as Reason };
}

function memoryStorage(initial: Record<string, unknown> = {}) {
  const data: Record<string, unknown> = { ...initial };
  const area: PolicyStorageArea = {
    async get(keys) {
      const list = typeof keys === "string" ? [keys] : keys;
      return Object.fromEntries(list.filter((key) => key in data).map((key) => [key, data[key]]));
    },
    async set(items) {
      Object.assign(data, items);
    },
  };
  return { area, data };
}

describe("shared policy.csv table", () => {
  const lines = readFileSync(csvPath, "utf8")
    .split(/\r?\n/)
    .slice(1)
    .filter((line) => line.trim() !== "");

  it("loads at least 40 shared cases", () => {
    expect(lines.length).toBeGreaterThanOrEqual(40);
  });

  for (const line of lines) {
    const cols = line.split(",");
    const caseName = cols[0]!;
    it(`case ${caseName}`, () => {
      const policy: Policy = {
        enabled: parseBool(cols[1]!),
        types: parseList(cols[2]!),
        min_bytes: Number(cols[3]),
        skip_sites: parseList(cols[4]!),
        hidden_button_sites: [],
        bypass_key: "alt",
        private_windows: parseBool(cols[5]!),
        take_inline: parseBool(cols[6]!),
        clipboard: false,
        update_rules: true,
        site_rules: parseRules(cols[7]!),
      };
      const seen: Seen = {
        link: cols[8]!,
        site: cols[9]!,
        name: cols[10]!,
        content_type: cols[11] === "" ? null : cols[11]!,
        size: cols[12] === "" ? null : Number(cols[12]),
        method: cols[13]!,
        private: parseBool(cols[14]!),
        key_held: parseBool(cols[15]!),
        inline: parseBool(cols[16]!),
        once: parseBool(cols[17]!),
      };
      expect(decide(policy, seen)).toEqual(parseExpected(cols[18]!));
    });
  }
});

describe("default policy and helpers", () => {
  it("matches V50 start values", () => {
    expect(DEFAULT_POLICY).toEqual({
      enabled: true,
      types: ["zip", "rar", "7z", "exe", "msi", "iso", "mp4", "mkv", "mp3", "pdf"],
      min_bytes: 512_000,
      skip_sites: [],
      hidden_button_sites: [],
      bypass_key: "alt",
      private_windows: false,
      take_inline: true,
      clipboard: false,
      update_rules: true,
      site_rules: [],
      revision: 1,
    });
  });

  it("normalizes sites, hidden button sites, MIME extensions, and modifier keys", () => {
    expect(siteOf("")).toBe("");
    expect(siteOf("http://:bad")).toBe("");
    expect(siteOf("*.Bank.VN:443/path")).toBe("bank.vn");
    expect(onSite("", "bank.vn")).toBe(false);
    expect(onSite("bank.vn", "")).toBe(false);
    expect(hiddenButtonSite({ ...DEFAULT_POLICY, hidden_button_sites: ["video.test"] }, "https://cdn.video.test/a.mp4")).toBe(true);
    expect(hiddenButtonSite({ ...DEFAULT_POLICY, hidden_button_sites: ["video.test"] }, "not-a-url")).toBe(false);

    expect(modifierHeld({ altKey: true }, "alt")).toBe(true);
    expect(modifierHeld({ ctrlKey: true }, "ctrl")).toBe(true);
    expect(modifierHeld({ shiftKey: true }, "shift")).toBe(true);
    expect(modifierHeld({}, "alt")).toBe(false);

    expect(isEngineOffError(new BridgeError("engine.not_started"))).toBe(true);
    expect(isEngineOffError(new BridgeError("host.missing"))).toBe(true);
    expect(isEngineOffError(new BridgeError("capture.refused"))).toBe(false);
    expect(isEngineOffError(new Error("other"))).toBe(false);

    expect(isCapturePolicy(DEFAULT_POLICY)).toBe(true);
    expect(isCapturePolicy(null)).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, bypass_key: "meta" })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, types: [1] })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, site_rules: [{ site: "a.test", types: ["zip"], min_bytes: 0, take_inline: true }] })).toBe(true);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, site_rules: [{ site: "a.test", types: [1], min_bytes: 0, take_inline: true }] })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, site_rules: [{ site: "a.test", types: ["zip"], min_bytes: -1, take_inline: true }] })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, site_rules: [{ site: "a.test", types: ["zip"], min_bytes: 0, take_inline: "yes" }] })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, site_rules: [null] })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, min_bytes: -1 })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, private_windows: "no" })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, take_inline: "no" })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, clipboard: "no" })).toBe(false);
    expect(isCapturePolicy({ ...DEFAULT_POLICY, update_rules: "no" })).toBe(false);

    expect(policyFromEvent({ kind: "module", name: POLICY_CHANGED_EVENT, data: DEFAULT_POLICY })).toEqual(DEFAULT_POLICY);
    expect(policyFromEvent({ kind: "module", name: POLICY_CHANGED_EVENT, data: { bad: true } })).toBeNull();
    expect(policyFromEvent({ kind: "module", name: "other", data: DEFAULT_POLICY })).toBeNull();
    expect(policyFromEvent(null)).toBeNull();

    const miss = buildMiss(
      { link: "https://files.test/path/doc.pdf?x=1", site: "", name: "" },
      "https://files.test/",
      "small",
      () => new Date("2026-12-31T00:00:00.000Z"),
    );
    expect(buildMiss({ link: "https://files.test/a.zip", site: "files.test", name: "a.zip" }, "", "off").reason).toBe("off");
    expect(miss).toEqual({
      at: "2026-12-31T00:00:00.000Z",
      link: "https://files.test/path/doc.pdf?x=1",
      page: "https://files.test/",
      name: "doc.pdf",
      site: "files.test",
      reason: "small",
    });
  });

  it("matches all audio/video/archive MIME patterns and dot-only filenames", () => {
    const policy: Policy = {
      ...DEFAULT_POLICY,
      types: [
        "audio/*",
        "video/*",
        "application/vnd.rar",
        "application/x-7z-compressed",
        "application/x-iso9660-image",
        "application/x-msdownload",
        "application/x-msi",
        "application/zip",
        "",
      ],
    };
    for (const name of [
      "a.flac", "a.m4a", "a.ogg", "a.wav", "a.aac", "a.opus",
      "a.webm", "a.mov", "a.avi", "a.mkv", "a.rar", "a.7z", "a.iso", "a.exe", "a.msi", "a.zip",
    ]) {
      expect(
        decide(policy, {
          link: `https://files.test/${name}`,
          site: "files.test",
          name,
          content_type: null,
          size: null,
          method: "GET",
          private: false,
          key_held: false,
          inline: false,
          once: false,
        }),
      ).toEqual({ kind: "take" });
    }
    expect(
      decide(policy, {
        link: "https://files.test/unknown.xyz",
        site: "files.test",
        name: "unknown.xyz",
        content_type: null,
        size: null,
        method: "GET",
        private: false,
        key_held: false,
        inline: false,
        once: false,
      }),
    ).toEqual({ kind: "leave", reason: "type" });
    expect(
      decide(policy, {
        link: "https://files.test/.hidden",
        site: "files.test",
        name: ".hidden",
        content_type: "text/plain",
        size: null,
        method: "GET",
        private: false,
        key_held: false,
        inline: false,
        once: false,
      }),
    ).toEqual({ kind: "leave", reason: "type" });
  });
});

describe("createPolicyStore live events and offline cache", () => {
  it("propagates min_bytes=5MB to both Chrome and Firefox within 1s and leaves 2MB file as small_ac1", async () => {
    const listeners: ((event: unknown) => void)[] = [];
    const missedCalls: { browser: string; body: CaptureMiss }[] = [];
    const chromeLocal = memoryStorage();
    const firefoxLocal = memoryStorage();

    const makeBrowserStore = (browser: string, local: ReturnType<typeof memoryStorage>) =>
      createPolicyStore({
        call: async (method, path, body) => {
          if (method === "GET" && path === "/capture-policy") return DEFAULT_POLICY as never;
          if (method === "POST" && path === "/captures/missed") {
            missedCalls.push({ browser, body: body as CaptureMiss });
          }
          return undefined as never;
        },
        listen: (_kinds, onEvent) => {
          listeners.push(onEvent);
        },
        local: () => local.area,
        now: () => new Date("2026-12-31T00:00:00.000Z"),
      });

    const chromeStore = makeBrowserStore("chrome", chromeLocal);
    const firefoxStore = makeBrowserStore("firefox", firefoxLocal);
    await Promise.all([chromeStore.sync(), firefoxStore.sync()]);

    const updated: CapturePolicy = { ...DEFAULT_POLICY, min_bytes: 5_000_000, revision: 2 };
    const started = Date.now();
    for (const listener of listeners) {
      listener({ kind: "module", name: POLICY_CHANGED_EVENT, version: 1, subject: "capture_policy", data: updated });
    }
    await Promise.resolve();

    const twoMb: Seen = {
      link: "https://files.test/archive.zip",
      site: "files.test",
      name: "archive.zip",
      content_type: "application/zip",
      size: 2_000_000,
      method: "GET",
      private: false,
      key_held: false,
      inline: false,
      once: false,
    };
    const chromeDecision = decide(await chromeStore.current(), twoMb);
    const firefoxDecision = decide(await firefoxStore.current(), twoMb);
    expect(Date.now() - started).toBeLessThan(1_000);
    expect(chromeDecision).toEqual({ kind: "leave", reason: "small" });
    expect(firefoxDecision).toEqual({ kind: "leave", reason: "small" });

    if (chromeDecision.kind === "leave") {
      await chromeStore.reportMiss(buildMiss(twoMb, "https://files.test", chromeDecision.reason, () => new Date("2026-12-31T00:00:00.000Z")));
    }
    if (firefoxDecision.kind === "leave") {
      await firefoxStore.reportMiss(buildMiss(twoMb, "https://files.test", firefoxDecision.reason, () => new Date("2026-12-31T00:00:00.000Z")));
    }
    expect(missedCalls).toHaveLength(2);
    expect(missedCalls.map((row) => [row.browser, row.body.reason])).toEqual([
      ["chrome", "small"],
      ["firefox", "small"],
    ]);
    expect(chromeLocal.data[POLICY_STORAGE_KEY]).toEqual(updated);
    expect(firefoxLocal.data[POLICY_STORAGE_KEY]).toEqual(updated);
  });

  it("uses last known policy from storage.local when engine is off_ac2", async () => {
    const saved: CapturePolicy = { ...DEFAULT_POLICY, skip_sites: ["bank.vn"], revision: 3 };
    const local = memoryStorage({ [POLICY_STORAGE_KEY]: saved });
    const session = memoryStorage();
    const store = createPolicyStore({
      call: async () => {
        throw new BridgeError("engine.not_started");
      },
      listen: () => undefined,
      local: () => local.area,
      session: () => session.area,
      now: () => new Date("2026-12-31T00:00:00.000Z"),
    });

    const policy = await store.current();
    expect(policy).toEqual(saved);
    expect(
      decide(policy, {
        link: "https://bank.vn/statement.zip",
        site: "bank.vn",
        name: "statement.zip",
        content_type: null,
        size: 1_000_000,
        method: "GET",
        private: false,
        key_held: false,
        inline: false,
        once: false,
      }),
    ).toEqual({ kind: "leave", reason: "site" });
  });

  it("keeps engine_off misses in storage.session newest first up to MAX_MISSED and tracks bypass keys", async () => {
    let clock = 10_000;
    const session = memoryStorage();
    const store = createPolicyStore({
      call: async () => {
        throw new BridgeError("host.missing");
      },
      listen: () => undefined,
      session: () => session.area,
      now: () => new Date(clock),
    });

    for (let i = 0; i < MAX_MISSED + 5; i += 1) {
      await store.recordEngineOff({
        at: new Date(clock + i * 1000).toISOString(),
        link: `https://files.test/f${String(i)}.zip`,
        page: "",
        name: `f${String(i)}.zip`,
        site: "files.test",
      });
    }
    const rows = await store.engineOffMisses();
    expect(rows).toHaveLength(MAX_MISSED);
    expect(rows[0]?.name).toBe(`f${String(MAX_MISSED + 4)}.zip`);
    expect(rows[0]?.reason).toBe("engine_off");
    expect(rows[MAX_MISSED - 1]?.name).toBe("f5.zip");

    // Reporting a miss with reason engine_off stores in session without calling engine.
    await store.reportMiss({
      at: new Date(clock).toISOString(),
      link: "https://files.test/direct.zip",
      page: "",
      name: "direct.zip",
      site: "files.test",
      reason: "engine_off",
    });
    expect((await store.engineOffMisses())[0]?.name).toBe("direct.zip");

    // Bypass key tracking window.
    expect(store.isKeyHeld("alt")).toBe(false);
    store.noteModifier({ alt: true, ctrl: false, shift: false });
    expect(store.isKeyHeld("alt")).toBe(true);
    expect(store.isKeyHeld("ctrl")).toBe(false);
    clock += 4_000;
    expect(store.isKeyHeld("alt")).toBe(false);
  });

  it("handles stale revisions, storage errors, invalid cached rows, and absent storage safely", async () => {
    const broken: PolicyStorageArea = {
      get: vi.fn(async () => {
        throw new Error("read failed");
      }),
      set: vi.fn(async () => {
        throw new Error("write failed");
      }),
    };
    const store = createPolicyStore({
      call: async () => {
        throw new Error("offline");
      },
      listen: () => undefined,
      local: () => broken,
      session: () => broken,
    });

    expect(store.peek()).toEqual(DEFAULT_POLICY);
    expect(await store.sync()).toEqual(DEFAULT_POLICY);
    expect(await store.apply({ ...DEFAULT_POLICY, revision: 5 })).toBe(true);
    expect(await store.apply({ ...DEFAULT_POLICY, revision: 4 })).toBe(false);
    await store.reportMiss({
      at: "2026-12-31T00:00:00.000Z",
      link: "https://files.test/a.zip",
      page: "",
      name: "a.zip",
      site: "files.test",
      reason: "small",
    });
    expect(await store.engineOffMisses()).toEqual([]);

    const badSession = memoryStorage({
      [ENGINE_OFF_STORAGE_KEY]: ["bad", { at: "2026-12-31T00:00:00.000Z", link: "https://a.test/x", page: "", name: "x", site: "a.test", reason: "engine_off" }],
    });
    const cleanStore = createPolicyStore({
      call: async () => ({ not: "a policy" }) as never,
      listen: () => undefined,
      session: () => badSession.area,
    });
    expect(await cleanStore.sync()).toEqual(DEFAULT_POLICY);
    expect((await cleanStore.engineOffMisses()).length).toBe(1);

    const noStorage = createPolicyStore({
      call: async () => DEFAULT_POLICY as never,
      listen: (_kinds, onEvent) => {
        onEvent({ kind: "other" });
      },
      local: () => memoryStorage({ [POLICY_STORAGE_KEY]: { invalid: true } }).area,
    });
    expect(await noStorage.sync()).toEqual(DEFAULT_POLICY);
    noStorage.noteModifier({ alt: true, ctrl: false, shift: false });
    expect(noStorage.isKeyHeld("alt")).toBe(true);
    expect(await noStorage.engineOffMisses()).toEqual([]);
    await noStorage.recordEngineOff({
      at: "2026-12-31T00:00:00.000Z",
      link: "https://a.test/x",
      page: "",
      name: "x",
      site: "a.test",
    });
  });
});
