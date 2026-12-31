// Shapes the blocks draw. Blocks get everything as properties, so they own these copies;
// they follow api/openapi.yaml (Download, Progress) and the segment of the planner.
export type State = "held" | "queued" | "running" | "paused" | "completed" | "failed";
export type Kind = "video" | "audio" | "image" | "document" | "program" | "archive" | "other";
export type ListMode = "simple" | "full";
export type Failure = { code: string; values: Record<string, string> };

export type Segment = { start: number; end: number; done: number; lane: string };
export type Progress = {
  id: string;
  done: number;
  size: number | null;
  bytes_per_sec: number;
  left_seconds: number | null;
};

export type Download = {
  id: string;
  name: string;
  site: string;
  url: string;
  target: { root: string; folder: string; name: string | null };
  kind: Kind;
  state: State;
  desired_state: "running" | "paused";
  hold: Failure | null;
  paused_by: string | null;
  done: number;
  size: number | null;
  plan: { connections: number | null; bytes_per_sec: number | null; queue: string | null; priority: -1 | 0 | 1 };
  failure: Failure | null;
  extras: Record<string, unknown>;
  resumable: boolean;
  verified: "matched" | "mismatched" | "unchecked";
  scan: "clean" | "infected" | "none" | "unchecked";
  presence: "here" | "gone" | "disk_away";
  passage?: { seconds: number | null; page: number | null };
  tags: string[];
  note: string;
  page_url: string | null;
  group: string | null;
  owner: string;
  by: string;
  added_at: string;
  finished_at: string | null;
  revision: number;
};

// download_here: completed and without system.open; it opens /content
export type RowAction =
  | "download_here" | "details" | "urgent" | "settings" | "copy_link" | "open_page" | "again" | "move"
  | "send" | "queue" | "pause" | "resume" | "open" | "open_folder" | "remove" | "verify";

export interface RowActions {
  toggle(id: string): void;
  select(id: string, range: boolean): void;
  menu(id: string): void;
  act(id: string, action: RowAction): void;
}

// What one row of the list can ask for. A fix is the one button of a stopped download.
export type Fix = "relink" | "choose_folder" | "approve" | "verify";

export interface ListActions {
  toggle(id: string, range: boolean): void;
  pause(id: string): void;
  resume(id: string): void;
  fix(id: string, fix: Fix): void;
  saveHere(id: string): void;
  menu(id: string): void;
}
