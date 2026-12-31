import { expect, test } from "vitest";
import type { Download, DownloadChange, Saved } from "../data/store.ts";
import {
  cellText,
  chosenFields,
  endOf,
  firstRunning,
  itemAt,
  knownIds,
  layoutOf,
  markStopAfter,
  modeFields,
  place,
  problemCode,
  reorder,
  runPress,
  sameList,
  sortOf,
  toolDisabled,
  toolIds,
  tracks,
  type ColumnId,
  type PressAct,
} from "../views/downloads/columns.ts";

const say = (key: string) => key;

test("known ids drop an unknown name, a repeat, and an empty read", () => {
  expect(knownIds(["name", "size"], undefined)).toEqual([]);
  expect(knownIds(["name", "size"], ["size", "rating", "size", "name"])).toEqual(["size", "name"]);
});

test("reorder swaps inside the list and leaves the ends", () => {
  const list = ["a", "b", "c"];
  expect(reorder(list, -1, 1)).toEqual(list);
  expect(reorder(list, 0, -1)).toEqual(list);
  expect(reorder(list, 3, 1)).toEqual(list);
  expect(reorder(list, 2, 1)).toEqual(list);
  expect(reorder(list, 1, -1)).toEqual(["b", "a", "c"]);
  expect(reorder(list, 0, 1)).toEqual(["b", "a", "c"]);
});

test("place keeps the chosen order and then the rest", () => {
  expect(place(["name", "size", "site"], ["site"])).toEqual(["site", "name", "size"]);
  expect(place(["name", "size"], [])).toEqual(["name", "size"]);
});

test("sameList matches order and length", () => {
  expect(sameList(["name"], ["name"])).toBe(true);
  expect(sameList(["name"], ["name", "size"])).toBe(false);
  expect(sameList(["name", "size"], ["size", "name"])).toBe(false);
});

test("fields, tracks and layout follow the saved columns or the mode", () => {
  expect(sortOf("name")).toBe("name");
  expect(sortOf("size")).toBeNull();
  expect(endOf("size")).toBe(true);
  expect(endOf("name")).toBe(false);
  const fields = chosenFields(["rating", "size", "name"]);
  expect(fields.map((field) => field.id)).toEqual(["size", "name"]);
  expect(fields.map((field) => field.sort)).toEqual([null, "name"]);
  expect(modeFields("simple").some((field) => field.id === "connections")).toBe(false);
  expect(modeFields("full").some((field) => field.id === "connections")).toBe(true);
  expect(tracks([])).toBe("minmax(0, 1fr)");
  expect(tracks(["name"])).toBe("minmax(240px, 1fr)");
  expect(layoutOf("simple", undefined)).toMatchObject({ custom: false, picker: false, ids: undefined, tracks: "", unit: "MB/s" });
  const empty = layoutOf("full", { columns: ["colour"], toolbar: [] } as never);
  expect(empty).toMatchObject({ custom: false, picker: true, ids: undefined, tracks: "" });
  expect(empty.fields.some((field) => field.id === "connections")).toBe(true);
  const saved = layoutOf("full", { columns: ["name", "colour", "site"], toolbar: ["add"], speed_unit: "Mbit/s" } as never);
  expect(saved.ids).toEqual(["name", "site"]);
  expect(saved.custom).toBe(true);
  expect(saved.unit).toBe("Mbit/s");
  expect(saved.tracks).toContain("240px");
  expect(toolIds(undefined)).toBeUndefined();
  expect(toolIds({ toolbar: ["bogus", "schedule", "schedule"] } as never)).toEqual(["schedule"]);
});

test("cell text uses the live numbers when they exist", () => {
  const item = { name: "ubuntu.iso", site: "releases.ubuntu.com", size: 5_900_000_000, done: 3_600_000_000, added_at: "2026-03-01T00:00:00.000Z" };
  const live = { done: 100, size: 200, bytes_per_sec: 1_500_000, left_seconds: 30 as number | null };
  expect(cellText("name", item, undefined, "vi", "MB/s", say)).toBe("ubuntu.iso");
  expect(cellText("site", item, undefined, "vi", "MB/s", say)).toBe("releases.ubuntu.com");
  expect(cellText("size", item, undefined, "vi", "MB/s", say)).toBe("5,9 GB");
  expect(cellText("size", { ...item, size: null }, undefined, "en", "MB/s", say)).toBe("\u2014");
  expect(cellText("size", item, { ...live, size: null }, "vi", "MB/s", say)).toBe("\u2014");
  expect(cellText("progress", item, undefined, "vi", "MB/s", say)).toBe("61%");
  expect(cellText("progress", { ...item, size: null }, undefined, "vi", "MB/s", say)).toBe("\u2014");
  expect(cellText("progress", { ...item, size: 0 }, undefined, "vi", "MB/s", say)).toBe("\u2014");
  expect(cellText("speed", item, undefined, "vi", "MB/s", say)).toBe("");
  expect(cellText("speed", item, live, "vi", "MB/s", say)).toBe("1,5 MB/s");
  expect(cellText("speed", item, live, "en", "Mbit/s", say)).toContain("Mbit/s");
  expect(cellText("left", item, undefined, "vi", "MB/s", say)).toBe("");
  expect(cellText("left", item, { ...live, left_seconds: null }, "vi", "MB/s", say)).toBe("");
  expect(cellText("left", item, live, "vi", "MB/s", say)).toBe("time.seconds");
  const added = cellText("added", item, undefined, "vi", "MB/s", say);
  const addedEn = cellText("added", item, undefined, "en", "MB/s", say);
  expect(added).not.toBe("\u2014");
  expect(addedEn).not.toBe(added);
  expect(cellText("added", { ...item, added_at: "not-a-date" }, undefined, "vi", "MB/s", say)).toBe("\u2014");
});

test("the first running download is the one stop-after can mark", () => {
  const running = { state: "running" };
  const read = (id: string) => (id === "gone" ? undefined : { state: id });
  expect(firstRunning([], read)).toBeUndefined();
  expect(firstRunning(["gone", "paused"], read)).toBeUndefined();
  expect(firstRunning(["paused", "running"], read)?.state).toBe("running");
  expect(running.state).toBe("running");
  expect(itemAt({ indexOf: () => undefined, at: () => "x" }, "a")).toBeUndefined();
  expect(itemAt({ indexOf: () => 1, at: (index) => (index === 1 ? "row" : undefined) }, "a")).toBe("row");
});

test("problem codes and stop-after", async () => {
  expect(problemCode({ kind: "saved" })).toBeUndefined();
  expect(problemCode({ kind: "conflict" })).toBe("revision.old");
  expect(problemCode({ kind: "failed", code: "setting.invalid" })).toBe("setting.invalid");
  const seen: DownloadChange[] = [];
  const change = (id: string, body: DownloadChange): Promise<Saved> => {
    seen.push(body);
    return Promise.resolve(id === "bad" ? { kind: "failed", code: "setting.invalid" } : { kind: "saved" });
  };
  expect(await markStopAfter(undefined, change)).toBeUndefined();
  const item = { id: "dl_1", extras: { stop_queue_after: false } } as Download;
  expect(await markStopAfter(item, change)).toBeUndefined();
  expect(seen[0]?.extras?.stop_queue_after).toBe(true);
  expect(await markStopAfter({ ...item, id: "bad", extras: { ...item.extras, stop_queue_after: true } }, change)).toBe("setting.invalid");
  expect(seen[1]?.extras?.stop_queue_after).toBe(false);
});

function act(over: Partial<PressAct> = {}): PressAct & { said: Array<string | undefined>; gone: string[] } {
  const said: Array<string | undefined> = [];
  const gone: string[] = [];
  return {
    said,
    gone,
    go: (path) => gone.push(path),
    running: undefined,
    change: () => Promise.resolve({ kind: "saved" }),
    pauseAll: () => Promise.resolve({ kind: "saved" }),
    resumeAll: () => Promise.resolve({ kind: "done", id: "op", results: [], undoUntil: null }),
    say: (code) => said.push(code),
    ...over,
  };
}

test("a toolbar press goes to the page or reports the engine", async () => {
  const add = act();
  await runPress("add", add);
  expect(add.gone).toEqual(["/downloads/add"]);
  const schedule = act();
  await runPress("schedule", schedule);
  expect(schedule.gone).toEqual(["/schedule"]);
  const paused = act();
  await runPress("pause_all", paused);
  expect(paused.said).toEqual([undefined]);
  const pauseFailed = act({ pauseAll: () => Promise.resolve({ kind: "failed", code: "setting.invalid" }) });
  await runPress("pause_all", pauseFailed);
  expect(pauseFailed.said).toEqual(["setting.invalid"]);
  const resumed = act();
  await runPress("resume_all", resumed);
  expect(resumed.said).toEqual([undefined]);
  const resumeFailed = act({ resumeAll: () => Promise.resolve({ kind: "failed", code: "engine.unreachable" }) });
  await runPress("resume_all", resumeFailed);
  expect(resumeFailed.said).toEqual(["engine.unreachable"]);
  const stopped = act();
  await runPress("stop_after", stopped);
  expect(stopped.said).toEqual([undefined]);
  const marked = act({
    running: { id: "dl_1", extras: { stop_queue_after: false } } as Download,
    change: () => Promise.resolve({ kind: "conflict" }),
  });
  await runPress("stop_after", marked);
  expect(marked.said).toEqual(["revision.old"]);
  const removed = act({ selection: { scope: { ids: ["a", "b"] }, count: 2 } });
  await runPress("remove", removed);
  expect(removed.gone).toEqual(["/downloads/remove?ids=a,b"]);
  const removedAll = act({ selection: { scope: { filter: "" }, count: 5 } });
  await runPress("remove", removedAll);
  expect(removedAll.gone).toEqual(["/downloads/remove?all=1&count=5"]);
  const removedNone = act();
  await runPress("remove", removedNone);
  expect(removedNone.gone).toEqual([]);
});

test("toolDisabled locks every tool offline, stop_after without running, and remove without selection", () => {
  const running = { id: "dl_1" } as Download;
  const selection = { scope: { ids: ["a"] }, count: 1 };
  expect(toolDisabled("add", true, running, selection)).toBe(true);
  expect(toolDisabled("add", false, undefined, undefined)).toBe(false);
  expect(toolDisabled("stop_after", false, undefined, selection)).toBe(true);
  expect(toolDisabled("stop_after", false, running, undefined)).toBe(false);
  expect(toolDisabled("remove", false, running, undefined)).toBe(true);
  expect(toolDisabled("remove", false, undefined, selection)).toBe(false);
});

test("column ids stay the catalogue", () => {
  const ids: ColumnId[] = ["name", "progress", "size", "speed", "left", "added", "site"];
  expect(chosenFields(ids)).toHaveLength(ids.length);
});
