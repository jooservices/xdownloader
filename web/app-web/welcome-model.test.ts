import { expect, test } from "vitest";
import type { Capabilities, Client, Root } from "@xdownloader/data";
import {
  BROWSERS,
  TRY_URL,
  canJumpToStep,
  extensionClient,
  isGuideDone,
  isOffline,
  isRemoteSetup,
  mapSetupError,
  pickDefaultRoot,
  rootById,
  shouldSaveRoot,
  writableRoots,
} from "../views/access/welcome-model.ts";

const root = (id: string, extra: Partial<Root> = {}): Root => ({
  id,
  path: `/${id}`,
  free_bytes: 1_000_000_000,
  total_bytes: 2_000_000_000,
  writable: true,
  default: false,
  ...extra,
});

const client = (id: string, kind: Client["kind"], name = id): Client => ({
  id,
  name,
  kind,
  role: "member",
  scope: "add_only",
  created_at: "2026-12-22T20:00:00Z",
  last_used_at: null,
});

const caps = (extra: Partial<Capabilities> = {}): Capabilities => ({
  version: "1.0.0",
  api: "v1",
  modules: ["core"],
  capabilities: ["setup.needed"],
  conflicts: [],
  local: true,
  user: { name: "", role: "admin" },
  ...extra,
});

test("constants match the ticket contract", () => {
  expect(TRY_URL).toBe("https://github.com/jooservices/xdownloader/raw/main/README.md");
  expect(BROWSERS).toEqual(["Chrome", "Edge", "Firefox"]);
});

test("writableRoots keeps only writable roots and pickDefaultRoot follows chosen, saved, default, then first", () => {
  const ro = root("ro", { writable: false, default: true });
  const a = root("a");
  const b = root("b", { default: true });
  const list = writableRoots([ro, a, b]);
  expect(list.map((item) => item.id)).toEqual(["a", "b"]);
  expect(pickDefaultRoot(list, "a", "b")).toBe("b");
  expect(pickDefaultRoot(list, "a", "missing")).toBe("a");
  expect(pickDefaultRoot(list, "missing", "")).toBe("b");
  expect(pickDefaultRoot([a], undefined, "")).toBe("a");
  expect(pickDefaultRoot([], undefined, "")).toBe("");
  expect(rootById(list, "b")?.id).toBe("b");
  expect(rootById(list, "missing")).toBeUndefined();
});

test("extensionClient finds the first extension client", () => {
  expect(extensionClient([client("c1", "cli"), client("c2", "app")])).toBeUndefined();
  expect(extensionClient([client("c1", "cli"), client("c2", "extension", "Chrome")])?.name).toBe("Chrome");
});

test("isRemoteSetup, isGuideDone, isOffline and canJumpToStep reflect setup state", () => {
  expect(isRemoteSetup(undefined, false)).toBe(false);
  expect(isRemoteSetup(caps({ local: true }), false)).toBe(false);
  expect(isRemoteSetup(caps({ local: false }), false)).toBe(true);
  expect(isRemoteSetup(caps({ local: true }), true)).toBe(true);

  expect(isGuideDone(undefined, false)).toBe(false);
  expect(isGuideDone(caps({ capabilities: ["setup.needed"] }), false)).toBe(false);
  expect(isGuideDone(caps({ capabilities: [], version: "sample" }), false)).toBe(false);
  expect(isGuideDone(caps({ capabilities: [] }), true)).toBe(false);
  expect(isGuideDone(caps({ capabilities: [] }), false)).toBe(true);

  expect(isOffline("open", true)).toBe(false);
  expect(isOffline("signed_out", true)).toBe(false);
  expect(isOffline("signed_out", false)).toBe(true);
  expect(isOffline("engine_stopped", true)).toBe(true);
  expect(isOffline("offline", true)).toBe(true);
  expect(isOffline("other_version", false)).toBe(true);

  expect(canJumpToStep(0, false, false)).toBe(true);
  expect(canJumpToStep(1, false, false)).toBe(false);
  expect(canJumpToStep(1, true, false)).toBe(true);
  expect(canJumpToStep(2, true, false)).toBe(true);
  expect(canJumpToStep(1, true, true)).toBe(false);
  expect(canJumpToStep(-1, true, false)).toBe(false);
  expect(canJumpToStep(3, true, false)).toBe(false);
});

test("mapSetupError routes code, password and banner errors and shouldSaveRoot avoids no-op patches", () => {
  expect(mapSetupError("setup.local_only")).toEqual({ field: "code", code: "setup.local_only" });
  expect(mapSetupError("password.weak")).toEqual({ field: "password", code: "password.weak" });
  expect(mapSetupError("setup.done")).toEqual({ field: "banner", code: "setup.done" });
  expect(mapSetupError("engine.unreachable")).toEqual({ field: "banner", code: "engine.unreachable" });

  expect(shouldSaveRoot("", undefined)).toBe(false);
  expect(shouldSaveRoot("rt_1", "rt_1")).toBe(false);
  expect(shouldSaveRoot("rt_2", "rt_1")).toBe(true);
  expect(shouldSaveRoot("rt_1", undefined)).toBe(true);
  expect(shouldSaveRoot("rt_1", undefined, false)).toBe(false);
});
