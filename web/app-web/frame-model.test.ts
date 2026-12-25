import { expect, test } from "vitest";
import { addressOf, placeOf, TABS, tabOf, visiblePages } from "./frame-model.ts";
import type { PageEntry } from "./pages.ts";

const caps = (capabilities: string[], role: "admin" | "member" | "viewer" = "admin") => ({
  version: "1",
  api: "v1" as const,
  modules: [],
  capabilities,
  conflicts: [],
  local: true,
  user: { name: "a", role },
});

const entry = (id: string, extra: Partial<PageEntry> = {}): PageEntry => ({ id, path: `/${id}`, title: "app.title", advanced: false, ...extra });

test("a page without conditions is shown, also before the engine has said what it can do", () => {
  expect(visiblePages([entry("a")], undefined, "simple").map((p) => p.id)).toEqual(["a"]);
});

test("a page that needs a capability waits until the engine lists it", () => {
  const list = [entry("fleet", { capability: "fleet" })];
  expect(visiblePages(list, undefined, "full")).toEqual([]);
  expect(visiblePages(list, caps([]), "full")).toEqual([]);
  expect(visiblePages(list, caps(["fleet"]), "full")).toHaveLength(1);
});

test("an advanced page is only in the full mode", () => {
  const list = [entry("jobs", { advanced: true })];
  expect(visiblePages(list, caps([]), "simple")).toEqual([]);
  expect(visiblePages(list, caps([]), "full")).toHaveLength(1);
});

test("a page for a role is hidden from the roles below it", () => {
  const list = [entry("users", { role: "admin" }), entry("mine", { role: "member" })];
  expect(visiblePages(list, caps([], "viewer"), "full")).toEqual([]);
  expect(visiblePages(list, caps([], "member"), "full").map((p) => p.id)).toEqual(["mine"]);
  expect(visiblePages(list, caps([], "admin"), "full")).toHaveLength(2);
  expect(visiblePages(list, undefined, "full")).toEqual([]);
});

test("the open place is read from the address", () => {
  const list = [entry("schedule")];
  expect(placeOf("/downloads", "", list)).toEqual({ group: "status", id: "all" });
  expect(placeOf("/downloads", "?state=running", list)).toEqual({ group: "status", id: "running" });
  expect(placeOf("/downloads", "?state=attention", list)).toEqual({ group: "status", id: "attention" });
  expect(placeOf("/downloads", "?state=nonsense", list)).toEqual({ group: "status", id: "all" });
  expect(placeOf("/downloads", "?filter=f1", list)).toEqual({ group: "filter", id: "f1" });
  expect(placeOf("/schedule", "", list)).toEqual({ group: "page", id: "schedule" });
  expect(placeOf("/downloads/dl_1/log", "", list)).toBeUndefined();
  expect(placeOf("/downloads/add", "", list)).toBeUndefined();
});

test("a place has an address", () => {
  const list = [entry("schedule", { path: "/schedule" })];
  expect(addressOf({ group: "status", id: "all" }, list)).toBe("/downloads");
  expect(addressOf({ group: "status", id: "paused" }, list)).toBe("/downloads?state=paused");
  expect(addressOf({ group: "filter", id: "f 1" }, list)).toBe("/downloads?filter=f%201");
  expect(addressOf({ group: "page", id: "schedule" }, list)).toBe("/schedule");
  expect(addressOf({ group: "page", id: "gone" }, list)).toBe("/downloads");
});

test("the bar of a phone marks the place that is open", () => {
  expect(tabOf("/downloads")).toBe("downloads");
  expect(tabOf("/downloads/dl_1/log")).toBe("downloads");
  expect(tabOf("/downloads/add")).toBe("add");
  expect(tabOf("/schedule")).toBe("schedule");
  expect(tabOf("/devices")).toBe("devices");
  expect(tabOf("/settings/general")).toBe("settings");
  expect(tabOf("/settings/other")).toBe("settings");
  expect(tabOf("/setup")).toBeUndefined();
});

test("every place of the bar has an address", () => {
  expect(TABS.map((tab) => [tab.id, tab.to])).toEqual([
    ["downloads", "/downloads"],
    ["schedule", "/schedule"],
    ["add", "/downloads/add"],
    ["devices", "/devices"],
    ["settings", "/settings/general"],
  ]);
});
