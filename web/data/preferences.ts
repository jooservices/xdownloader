import { preferencesToolbarValues } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";

export type Preferences = components["schemas"]["Preferences"];
export type ToolbarTool = Preferences["toolbar"][number];
export type RawPreferences = Omit<Preferences, "toolbar"> & {
  toolbar?: readonly string[];
};

export const TOOLBAR_TOOLS: readonly ToolbarTool[] = preferencesToolbarValues;

const KNOWN_TOOLS = new Set<string>(TOOLBAR_TOOLS);

/** Parses saved toolbar preferences (including older values without "remove"), dropping unknown ids and repeats. */
export function parseToolbar(raw: readonly string[] | undefined): ToolbarTool[] {
  const seen = new Set<string>();
  const kept: ToolbarTool[] = [];
  for (const id of raw ?? []) {
    if (KNOWN_TOOLS.has(id) && !seen.has(id)) {
      seen.add(id);
      kept.push(id as ToolbarTool);
    }
  }
  return kept;
}

/** Normalizes a preferences payload so older saved toolbar lists stay valid when loaded. */
export function parsePreferences(raw: RawPreferences): Preferences {
  return { ...raw, toolbar: parseToolbar(raw.toolbar) };
}
