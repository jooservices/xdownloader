import type { Key } from "@xdownloader/design/i18n";
import { fold, search, type Hit } from "../settings/search-model.ts";
import type { SettingsPage } from "../settings/types.ts";

export const FILES = 8;
export const SETTINGS_HITS = 5;
export const SUGGESTED = 3;

export type CommandId = "add" | "many" | "mode" | "pause" | "remove";

/** A command is { id, title: Key, words: Key[], run() }; run is bound by the view. */
export type Command = { id: CommandId; title: Key; words: Key[]; suggested: boolean };

/** A place the user can go to: the side list pages and the status entries. */
export type Place = { id: string; label: string; to: string };

export const COMMANDS: readonly Command[] = [
  { id: "add", title: "frame.add", words: ["palette.words.add"], suggested: true },
  { id: "many", title: "add.many_go", words: ["palette.words.many"], suggested: true },
  { id: "mode", title: "palette.mode", words: ["palette.words.mode"], suggested: true },
  { id: "pause", title: "frame.pause_all", words: ["palette.words.pause"], suggested: false },
  { id: "remove", title: "action.remove", words: ["palette.words.remove"], suggested: false },
];

export type Row =
  | { kind: "command"; id: CommandId; title: string }
  | { kind: "page"; id: string; title: string; to: string }
  | { kind: "setting"; id: string; title: string; to: string; hint: string }
  | { kind: "file"; id: string; title: string; hint: string };

export type Say = (key: Key) => string;

/** True when every word of the query is somewhere in the text, without accents or case. */
export function matches(query: string, texts: readonly string[]): boolean {
  const words = fold(query.trim()).split(/\s+/).filter((word) => word !== "");
  const hay = fold(texts.join(" "));
  return words.every((word) => hay.includes(word));
}

function isUsable(command: Command, busy: boolean, selected: boolean): boolean {
  if (command.id === "pause") {
    return busy;
  }
  if (command.id === "remove") {
    return selected;
  }
  return true;
}

/** The commands for a query. An empty query shows the suggested ones; "pause all" needs active work and "remove" needs a selection. */
export function commandsFor(query: string, say: Say, busy: boolean, selected = false): Command[] {
  const usable = COMMANDS.filter((command) => isUsable(command, busy, selected));
  if (query.trim() === "") {
    return usable.filter((command) => command.suggested);
  }
  return usable.filter((command) => matches(query, [say(command.title), ...command.words.map(say)]));
}

export function placesFor(query: string, places: readonly Place[]): Place[] {
  return query.trim() === "" ? [] : places.filter((place) => matches(query, [place.label]));
}

/** Settings found by the search of V47: only rows, and a page that has no row of its own is found by its name. */
export function settingsFor(query: string, settings: readonly SettingsPage[], say: Say): Hit[] {
  return query.trim() === "" ? [] : search(settings, query, say).slice(0, SETTINGS_HITS);
}

export function settingsAddress(hit: Hit): string {
  return `/settings/${hit.page.id}`;
}

/** Commands first, then pages, settings and files; the first row is what Enter runs. */
export function rowsFor(parts: { commands: Command[]; places: Place[]; settings: Hit[]; files: { id: string; name: string; site: string }[] }, say: Say): Row[] {
  return [
    ...parts.commands.map((command): Row => ({ kind: "command", id: command.id, title: say(command.title) })),
    ...parts.places.map((place): Row => ({ kind: "page", id: place.id, title: place.label, to: place.to })),
    ...parts.settings.map((hit): Row => ({
      kind: "setting",
      id: hit.row === null ? hit.page.id : hit.row.id,
      title: say(hit.row === null ? hit.page.title : hit.row.label),
      to: settingsAddress(hit),
      hint: say(hit.page.title),
    })),
    ...parts.files.map((file): Row => ({ kind: "file", id: file.id, title: file.name, hint: file.site })),
  ];
}

/** Arrow keys move over the rows and stop at both ends. -1 is the input. */
export function moved(current: number, step: 1 | -1, count: number): number {
  return Math.min(count - 1, Math.max(-1, current + step));
}
