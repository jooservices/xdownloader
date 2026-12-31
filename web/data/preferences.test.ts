import { expect, test } from "vitest";
import { ACCENTS } from "./frame.ts";
import { TOOLBAR_TOOLS, parsePreferences, parseToolbar, type Preferences } from "./preferences.ts";

const oldPreferences: Preferences = {
  language: "vi",
  theme: "system",
  accent: ACCENTS[0] as Preferences["accent"],
  text_size: "normal",
  speed_unit: "MB/s",
  mode: "simple",
  columns: ["name", "size"],
  toolbar: ["add", "pause_all"],
  sound: false,
  ask_before_adding: true,
  notify_when_done: true,
  ask_before_removing: true,
};

test("AC3 given an old preferences value without remove, when parsed, then it is accepted", () => {
  const parsed = parsePreferences(oldPreferences);
  expect(parsed).toEqual(oldPreferences);
  expect(parsed.toolbar).toEqual(["add", "pause_all"]);
});

test("toolbar enum comes from the API schema and includes remove", () => {
  expect(TOOLBAR_TOOLS).toEqual(["add", "pause_all", "resume_all", "stop_after", "schedule", "remove"]);
});

test("parseToolbar accepts old lists, remove, empty lists, missing lists, and drops unknown or repeated entries", () => {
  expect(parseToolbar(undefined)).toEqual([]);
  expect(parseToolbar([])).toEqual([]);
  expect(parseToolbar(["add", "pause_all", "resume_all", "stop_after", "schedule"])).toEqual([
    "add",
    "pause_all",
    "resume_all",
    "stop_after",
    "schedule",
  ]);
  expect(parseToolbar(["add", "remove", "schedule"])).toEqual(["add", "remove", "schedule"]);
  expect(parseToolbar(["bogus", "remove", "add", "remove", "legacy"])).toEqual(["remove", "add"]);
});
