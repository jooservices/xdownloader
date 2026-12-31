import { useText } from "@xdownloader/design/i18n";
import type { Download, RowAction, RowActions, State } from "./types.ts";

const BY_STATE: Record<State, RowAction[]> = {
  held: ["urgent", "settings", "move", "queue", "pause"],
  queued: ["urgent", "settings", "move", "queue", "pause"],
  running: ["settings", "queue", "pause"],
  paused: ["urgent", "settings", "move", "queue", "resume"],
  failed: ["settings", "move", "queue", "resume", "again"],
  completed: [],
};

function completedActions(can: string[]): RowAction[] {
  const place: RowAction[] = can.includes("system.open") ? ["open", "open_folder"] : ["download_here"];
  return [...place, "move", "again"];
}

/** The actions of the menu of one download, in the order they are shown. */
export function actionsFor(d: Pick<Download, "state" | "page_url"> & { hold?: Download["hold"] }, can: string[]): RowAction[] {
  const own = d.state === "completed" ? completedActions(can) : BY_STATE[d.state];
  return [
    ...(d.hold?.code === "source.human_check" ? (["verify"] as const) : []),
    ...own,
    ...(can.includes("fleet.move") ? (["send"] as const) : []),
    ...(d.page_url === null ? [] : (["open_page"] as const)),
    "details",
    "copy_link",
    "remove",
  ];
}

export function RowMenu(p: { item: Download; can: string[]; act: RowActions }) {
  const t = useText();
  return (
    <div role="menu" className="row-menu">
      {actionsFor(p.item, p.can).map((action) => (
        <button
          key={action}
          type="button"
          role="menuitem"
          onClick={() => p.act.act(p.item.id, action)}
        >
          {t(`action.${action}`)}
        </button>
      ))}
    </div>
  );
}
