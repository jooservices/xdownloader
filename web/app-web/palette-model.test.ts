import { expect, test } from "vitest";
import { pages as settings } from "../views/settings/pages.tsx";
import { COMMANDS, commandsFor, matches, moved, placesFor, rowsFor, settingsAddress, settingsFor } from "../views/palette/palette-model.ts";
import { placesFor as framePlaces } from "./frame-model.ts";
import { pages } from "./pages.ts";
import vi from "../design/i18n/vi.json" with { type: "json" };

const say = (key: string) => (vi as Record<string, string>)[key] ?? key;
const places = [
  { id: "status:all", label: "Tất cả", to: "/downloads" },
  { id: "queues", label: "Hàng đợi", to: "/queues" },
];

test("a query matches without accents, without case and by every word", () => {
  expect(matches("cai dat", ["Cài đặt"])).toBe(true);
  expect(matches("DOI cach", ["Đổi cách hiển thị"])).toBe(true);
  expect(matches("cai xyz", ["Cài đặt"])).toBe(false);
  expect(matches("   ", ["anything"])).toBe(true);
});

test("an empty query shows the three suggested commands, and pause all only when something runs", () => {
  expect(commandsFor("", say, true).map((c) => c.id)).toEqual(["add", "many", "mode"]);
  expect(commandsFor("dung tat", say, false)).toEqual([]);
  expect(commandsFor("dung tat", say, true).map((c) => c.id)).toEqual(["pause"]);
  expect(commandsFor("them", say, false).map((c) => c.id)).toEqual(["add", "many"]);
  expect(COMMANDS.every((c) => c.words.length > 0)).toBe(true);
});

test("remove is offered in the palette only when downloads are selected", () => {
  expect(commandsFor("", say, true, true).map((c) => c.id)).toEqual(["add", "many", "mode"]);
  expect(commandsFor("xoa", say, false, false)).toEqual([]);
  expect(commandsFor("xoa", say, false, true).map((c) => c.id)).toEqual(["remove"]);
});

test("pages are found only by a query", () => {
  expect(placesFor("", places)).toEqual([]);
  expect(placesFor("hang doi", places).map((p) => p.id)).toEqual(["queues"]);
});

test("settings come from the search of V47, at most five, and a page without rows is found by its name", () => {
  expect(settingsFor("", settings, say)).toEqual([]);
  const hits = settingsFor("ket noi", settings, say);
  expect(hits.length).toBeGreaterThan(0);
  expect(hits.length).toBeLessThanOrEqual(5);
  const users = settingsFor("nguoi dung", settings, say);
  expect(users[0]?.row).toBeNull();
  expect(settingsAddress(users[0] as (typeof users)[number])).toBe("/settings/users");
});

test("rows keep the order commands, pages, settings, files", () => {
  const rows = rowsFor(
    {
      commands: commandsFor("them", say, false),
      places: placesFor("hang", places),
      settings: settingsFor("nguoi dung", settings, say),
      files: [{ id: "dl_1", name: "a.iso", site: "x.org" }],
    },
    say,
  );
  expect(rows.map((r) => r.kind)).toEqual(["command", "command", "page", "setting", "file"]);
  expect(rows[3]).toMatchObject({ title: "Người dùng", to: "/settings/users" });
  const row = settingsFor("ket noi", settings, say).find((hit) => hit.row !== null);
  expect(rowsFor({ commands: [], places: [], settings: row ? [row] : [], files: [] }, say)[0]?.kind).toBe("setting");
});

test("arrows stop at the input and at the last row", () => {
  expect(moved(-1, -1, 3)).toBe(-1);
  expect(moved(-1, 1, 3)).toBe(0);
  expect(moved(2, 1, 3)).toBe(2);
  expect(moved(2, -1, 3)).toBe(1);
});

test("the places of the palette are the status entries and the pages the side list shows", () => {
  const found = framePlaces(pages, undefined, "simple", say);
  expect(found.map((p) => p.to)).toEqual(["/downloads", "/downloads?state=running", "/downloads?state=queued", "/downloads?state=paused", "/downloads?state=completed", "/downloads?state=attention", "/settings", "/queues", "/categories", "/browse"]);
  const hidden = framePlaces([{ id: "x", path: "/x", title: "settings.title", advanced: true }], undefined, "simple", say);
  expect(hidden.some((p) => p.id === "x")).toBe(false);
});
