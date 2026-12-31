import { Switch } from "@mantine/core";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import type { ListActions } from "@xdownloader/blocks/types.ts";
import { pauseAll, runOperation, useChanges, useConnection, useDownloadList, usePreferences, type Download, type Progress, type Saved } from "@xdownloader/data";
import { useLanguage, useText, type SpeedUnit } from "@xdownloader/design/i18n";
import { Dialog } from "@xdownloader/design/kit";
import { useEffect, useState, type ChangeEvent, type JSX } from "react";
import { useNavigate } from "react-router";
import {
  COLUMN_IDS,
  TOOL_IDS,
  cellText,
  columns,
  endOf,
  firstRunning,
  itemAt,
  knownIds,
  place,
  problemCode,
  reorder,
  runPress,
  sameList,
  toolDisabled,
  tools,
  type ColumnId,
  type ToolId,
} from "./columns.ts";
import { DEFAULT_SORT } from "./list-model.ts";
import type { SelectionTarget } from "./useSelection.ts";
import "./ColumnPicker.css";

type OrderProps<T extends string> = {
  label: string;
  rows: readonly T[];
  on: ReadonlySet<string>;
  title(id: T): string;
  disabled: boolean;
  onToggle(id: T, checked: boolean): void;
  onMove(id: T, step: -1 | 1): void;
};

function OrderList<T extends string>(p: OrderProps<T>): JSX.Element {
  const t = useText();
  return (
    <fieldset className="column-group">
      <legend>{p.label}</legend>
      {p.rows.map((id, index) => {
        const name = p.title(id);
        return (
          <div key={id} className="column-row">
            <Switch label={name} checked={p.on.has(id)} disabled={p.disabled} onChange={(event) => p.onToggle(id, event.currentTarget.checked)} />
            <button type="button" className="column-move" aria-label={`${t("columns.up")}: ${name}`} disabled={p.disabled || index === 0} onClick={() => p.onMove(id, -1)}>
              ↑
            </button>
            <button type="button" className="column-move" aria-label={`${t("columns.down")}: ${name}`} disabled={p.disabled || index === p.rows.length - 1} onClick={() => p.onMove(id, 1)}>
              ↓
            </button>
          </div>
        );
      })}
    </fieldset>
  );
}

async function persist<T extends string>(next: readonly T[], saved: readonly T[], write: (next: T[]) => Promise<Saved>): Promise<string | undefined> {
  if (sameList(next, saved)) {
    return undefined;
  }
  return problemCode(await write([...next]));
}

function useSavedOrder<T extends string>(
  catalogue: readonly T[],
  raw: readonly string[] | undefined,
  write: (next: T[]) => Promise<Saved>,
  setFault: (code: string | undefined) => void,
) {
  const saved = knownIds(catalogue, raw);
  const key = saved.join("\n");
  const [shown, setShown] = useState<T[]>(() => place(catalogue, saved));
  useEffect(() => {
    setShown(place(catalogue, knownIds(catalogue, raw)));
  }, [catalogue, key, raw]);
  const apply = (nextShown: T[], nextChosen: T[]) => {
    setShown(nextShown);
    void persist(nextChosen, saved, write).then((code) => {
      setFault(code);
      if (code !== undefined) {
        setShown(place(catalogue, saved));
      }
    });
  };
  const picked = () => new Set<string>(saved);
  return {
    shown,
    on: picked(),
    toggle(id: T, checked: boolean) {
      const next = picked();
      if (checked) {
        next.add(id);
      } else {
        next.delete(id);
      }
      apply(shown, shown.filter((item) => next.has(item)));
    },
    move(id: T, step: -1 | 1) {
      const nextShown = reorder(shown, shown.indexOf(id), step);
      apply(nextShown, nextShown.filter((item) => picked().has(item)));
    },
  };
}

function Editors(): JSX.Element {
  const t = useText();
  const { preferences, change } = usePreferences();
  const link = useConnection();
  const off = preferences === undefined || link.state !== "open";
  const [fault, setFault] = useState<string>();
  const columnOrder = useSavedOrder(COLUMN_IDS, preferences?.columns, (next) => change({ columns: next }), setFault);
  const toolOrder = useSavedOrder(TOOL_IDS, preferences?.toolbar, (next) => change({ toolbar: next }), setFault);
  return (
    <div className="column-form">
      {fault !== undefined && <p role="alert">{t("columns.failed", { code: fault })}</p>}
      <OrderList label={t("columns.columns")} rows={columnOrder.shown} on={columnOrder.on} title={(id: ColumnId) => t(columns[id].title)} disabled={off} onToggle={columnOrder.toggle} onMove={columnOrder.move} />
      <OrderList label={t("columns.toolbar")} rows={toolOrder.shown} on={toolOrder.on} title={(id: ToolId) => t(tools[id].title)} disabled={off} onToggle={toolOrder.toggle} onMove={toolOrder.move} />
    </div>
  );
}

/** The three lines at the end of the list header. The words stay in the column for the screen reader. */
export function ColumnButton(p: { onClick(): void }): JSX.Element {
  const t = useText();
  return (
    <button type="button" className="column-open" aria-label={t("columns.open")} onClick={p.onClick}>
      <svg className="column-lines" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="var(--ink-2)" strokeWidth="1.8" aria-hidden="true">
        <path d="M4 7h16M4 12h16M4 17h16" />
      </svg>
    </button>
  );
}

export function ColumnDialog(p: { onClose(): void }): JSX.Element {
  const t = useText();
  return (
    <Dialog title={t("columns.title")} onClose={p.onClose}>
      <Editors />
    </Dialog>
  );
}

function going(state: string): boolean {
  return state === "running" || state === "queued";
}

function RowAct(p: { item: Download; act: ListActions }): JSX.Element {
  const t = useText();
  if (p.item.state === "completed") {
    return (
      <button type="button" className="row-button" aria-label={t("action.download_here")} onClick={() => p.act.saveHere(p.item.id)}>
        <Glyph name="save_here" />
      </button>
    );
  }
  const play = !going(p.item.state);
  const run = () => (play ? p.act.resume(p.item.id) : p.act.pause(p.item.id));
  return (
    <button type="button" className="row-button" aria-label={t(play ? "action.resume" : "action.pause")} onClick={run}>
      <Glyph name={play ? "play" : "pause"} />
    </button>
  );
}

export function ChosenRow(p: {
  item: Download;
  ids: readonly ColumnId[];
  progress: Progress | undefined;
  unit: SpeedUnit;
  index: number;
  selected: boolean;
  current: boolean;
  top: number;
  height: number;
  act: ListActions;
}): JSX.Element {
  const t = useText();
  const lang = useLanguage();
  const toggle = (event: ChangeEvent<HTMLInputElement>) => p.act.toggle(p.item.id, (event.nativeEvent as MouseEvent).shiftKey === true);
  return (
    <div
      role="row"
      className="list-row"
      aria-current={p.current ? "true" : undefined}
      aria-rowindex={p.index + 2}
      aria-selected={p.selected}
      data-state={p.item.state}
      style={{ height: p.height, transform: `translateY(${p.top}px)` }}
    >
      <div role="gridcell" className="cell-check">
        <input type="checkbox" className="check" checked={p.selected} aria-label={t("row.select", { name: p.item.name })} onChange={toggle} />
      </div>
      {p.ids.map((id) => (
        <div key={id} role="gridcell" className={endOf(id) ? "cell-chosen end" : "cell-chosen"}>
          {cellText(id, p.item, p.progress, lang, p.unit, t)}
        </div>
      ))}
      <div role="gridcell" className="cell-actions">
        <RowAct item={p.item} act={p.act} />
        <button type="button" className="row-button" aria-label={t("list.more")} onClick={() => p.act.menu(p.item.id)}>
          <Glyph name="dots" />
        </button>
      </div>
    </div>
  );
}

export function ListToolbar(p: { ids: readonly ToolId[]; running: Download | undefined; selection?: SelectionTarget | undefined; off: boolean }): JSX.Element | null {
  const t = useText();
  const navigate = useNavigate();
  const change = useChanges();
  const [fault, setFault] = useState<string>();
  const press = (id: ToolId) =>
    void runPress(id, {
      go: (path) => void navigate(path),
      running: p.running,
      selection: p.selection,
      change,
      pauseAll,
      resumeAll: () => runOperation("resume", { filter: "" }),
      say: setFault,
    });
  if (p.ids.length === 0) {
    return null;
  }
  return (
    <div className="column-bar" role="toolbar" aria-label={t("columns.toolbar")}>
      {p.ids.map((id) => (
        <button key={id} type="button" className={id === "add" ? "column-tool column-tool-add" : "column-tool"} disabled={toolDisabled(id, p.off, p.running, p.selection)} onClick={() => press(id)}>
          {t(tools[id].title)}
        </button>
      ))}
      {fault !== undefined && <p role="alert">{t("columns.action_failed", { code: fault })}</p>}
    </div>
  );
}

function useRunning(): Download | undefined {
  const list = useDownloadList({ q: "", filter: "", sort: DEFAULT_SORT });
  return firstRunning(list.loaded(), (id) => itemAt(list, id));
}

/** The choices as a page, so a check can open them without pressing the list button. */
export function ColumnsPage(): JSX.Element {
  const t = useText();
  const { preferences } = usePreferences();
  const link = useConnection();
  const running = useRunning();
  return (
    <section className="column-page">
      <h1>{t("columns.title")}</h1>
      <ListToolbar ids={knownIds(TOOL_IDS, preferences?.toolbar)} running={running} off={preferences === undefined || link.state !== "open"} />
      <Editors />
    </section>
  );
}
