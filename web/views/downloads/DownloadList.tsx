import { useVirtualizer } from "@tanstack/react-virtual";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import { ListRow } from "@xdownloader/blocks/ListRow.tsx";
import type { Fix, ListActions, ListMode } from "@xdownloader/blocks/types.ts";
import { allGoing, removeFiles, runOperation, undoOperation, useChanges, useConnection, useDownload, useDownloadList, usePreferences, useProgress, type Download, type DownloadList as Page, type Keep, type Ran, type Scope } from "@xdownloader/data";
import { useLanguage, useText, type SpeedUnit } from "@xdownloader/design/i18n";
import { Message } from "@xdownloader/design/Message";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type JSX, type KeyboardEvent, type RefObject } from "react";
import { useNavigate, useOutletContext, useSearchParams } from "react-router";
import { ChosenRow, ColumnButton, ColumnDialog, ListToolbar } from "./ColumnPicker.tsx";
import { firstRunning, itemAt, layoutOf, toolIds, type ColumnId, type Field, type Layout } from "./columns.ts";
import { Empty, Ghosts, NoMatch, Offline, Unreadable } from "./ListStates.tsx";
import {
  DEFAULT_SORT, HEAD, HEAD_NARROW, LIST, NARROW, OVERSCAN, ROW, ROW_NARROW,
  ariaSort, commandOf, grouped, nextSort, problemOf, tickOf,
  type Press,
} from "./list-model.ts";
import { RemoveDialog, UndoNotice } from "./RemoveDialog.tsx";
import { useSelection, type Selection } from "./useSelection.ts";
import "@xdownloader/blocks/list.css";
import "./DownloadList.css";

function useNarrow(): boolean {
  return useSyncExternalStore(
    (fn) => {
      const media = matchMedia(NARROW);
      media.addEventListener("change", fn);
      return () => media.removeEventListener("change", fn);
    },
    () => matchMedia(NARROW).matches,
  );
}

type Place = { top: number; height: number };

// Live data for one row. Saved columns draw the chosen cells; until the preferences arrive the row stays the mode row.
function LiveRow(p: { item: Download; mode: ListMode; ids: readonly ColumnId[] | undefined; unit: SpeedUnit; index: number; place: Place; selected: boolean; current: boolean; act: ListActions }) {
  const stored = useDownload(p.item.id) ?? p.item;
  const progress = useProgress(p.item.id);
  if (p.ids === undefined) {
    return <ListRow item={stored} mode={p.mode} {...(progress ? { progress } : {})} index={p.index} selected={p.selected} current={p.current} top={p.place.top} height={p.place.height} act={p.act} />;
  }
  return <ChosenRow item={stored} ids={p.ids} progress={progress} unit={p.unit} index={p.index} selected={p.selected} current={p.current} top={p.place.top} height={p.place.height} act={p.act} />;
}

function Waiting(p: { index: number; place: Place }) {
  const t = useText();
  return (
    <div role="row" aria-busy="true" aria-label={t("list.waiting")} aria-rowindex={p.index + 2} className="list-row list-ghost" style={{ height: p.place.height, transform: `translateY(${p.place.top}px)` }}>
      <span role="gridcell" className="ghost-box" />
      <span role="gridcell" className="ghost-name" />
      <span role="gridcell" className="ghost-bar" />
    </div>
  );
}

function Head(p: { fields: Field[]; sort: string; all: boolean | "some"; picker: boolean; setSort(key: string): void; selectAll(): void; onColumns(): void }) {
  const t = useText();
  return (
    <div role="row" aria-rowindex={1} className="list-head">
      <div role="columnheader" className="cell-check">
        <input
          type="checkbox"
          className="check"
          aria-label={t("design.select_all")}
          checked={p.all === true}
          ref={(box) => void (box && (box.indeterminate = p.all === "some"))}
          onChange={p.selectAll}
        />
      </div>
      {p.fields.map((column) => (
        <div key={column.id} role="columnheader" className={`${column.extra ? "cell-extra" : ""}${column.end ? " end" : ""} col-${column.id}`} aria-sort={ariaSort(p.sort, column.sort)}>
          {column.sort === null ? (
            t(column.title)
          ) : (
            <button type="button" className="sorter" onClick={() => p.setSort(nextSort(p.sort, column.sort as string))}>
              {t(column.title)}
            </button>
          )}
        </div>
      ))}
      <div role="columnheader" className="cell-actions">
        <span className="sr">{t("list.more")}</span>
        {p.picker && <ColumnButton onClick={p.onColumns} />}
      </div>
    </div>
  );
}

function useActions(list: Page, say: (code: string) => void, pick: (id: string, range: boolean) => void): ListActions {
  const navigate = useNavigate();
  const change = useChanges();
  return useMemo(() => {
    const save = (id: string, state: "running" | "paused") =>
      void change(id, { desired_state: state }).then((saved) => saved.kind === "failed" && say(saved.code));
    const fixes: Record<Fix, (id: string) => void> = {
      relink: (id) => void navigate(`${LIST}/${id}/settings`),
      choose_folder: (id) => void navigate(`${LIST}/${id}/settings`),
      approve: (id) => save(id, "running"),
    };
    return {
      toggle: pick,
      pause: (id) => save(id, "paused"),
      resume: (id) => save(id, "running"),
      fix: (id, fix) => fixes[fix](id),
      saveHere: (id) => window.open(`/api/v1/downloads/${id}/content`, "_self"),
      menu: (id) => void navigate(`${LIST}/${id}/menu`),
    };
  }, [navigate, change, say, pick, list]);
}

function useWindow(list: Page, box: RefObject<HTMLDivElement | null>, narrow: boolean) {
  const head = narrow ? HEAD_NARROW : HEAD;
  const rows = useVirtualizer({
    count: list.total,
    getScrollElement: () => box.current,
    estimateSize: () => (narrow ? ROW_NARROW : ROW),
    overscan: OVERSCAN,
    scrollMargin: head,
  });
  useEffect(() => rows.measure(), [rows, narrow]);
  const items = rows.getVirtualItems();
  const first = rows.range?.startIndex;
  const key = items.map((item) => item.index).join();
  // The first row you can see asks first, so a jump with the scroll bar reads around it.
  useEffect(() => {
    const wanted = first === undefined ? [] : [first];
    [...wanted, ...items.map((item) => item.index)].forEach((index) => list.at(index) === undefined && list.need(index));
  }, [list, first, key]);
  return { rows, items, head };
}

type Chosen = ReturnType<typeof useSelection>;
type Undoable = { id: string; count: number; until: number };

function scopeOf(s: Selection, filter: string): Scope | undefined {
  if (s.all) {
    return { filter };
  }
  if (s.ids.size > 0) {
    return { ids: [...s.ids] };
  }
  return s.cursor === null ? undefined : { ids: [s.cursor] };
}

// P, Delete and the menu key: what the choice (or, with none, the row of the cursor) is asked to do.
function useCommands(list: Page, chosen: Chosen, filter: string, say: (code: string) => void) {
  const navigate = useNavigate();
  const [removing, setRemoving] = useState<Scope>();
  const [undo, setUndo] = useState<Undoable>();
  const { selection, press } = chosen;
  const report = useCallback(
    (done: Ran) => {
      const code = problemOf(done);
      if (code !== undefined) {
        say(code);
      }
    },
    [say],
  );
  const scope = scopeOf(selection, filter);
  const toggle = async (what: Scope) => report(await runOperation(allGoing("ids" in what ? what.ids : list.loaded()) ? "pause" : "resume", what));
  const confirm = async (files: Keep) => {
    const what = removing as Scope;
    setRemoving(undefined);
    const done = await removeFiles(what, files);
    report(done);
    if (done.kind === "done") {
      press("escape", false);
      done.undoUntil !== null && setUndo({ id: done.id, count: done.results.filter((item) => item.ok).length, until: done.undoUntil });
    }
  };
  const back = async () => {
    setUndo(undefined);
    const saved = await undoOperation((undo as Undoable).id);
    saved.kind === "failed" && say(saved.code);
  };
  const gone = useCallback(() => setUndo(undefined), []);
  const run = (command: NonNullable<ReturnType<typeof commandOf>>, shift: boolean) => {
    const asked = {
      press: () => press((command as { key: Press }).key, shift),
      toggle: () => scope !== undefined && void toggle(scope),
      remove: () => scope !== undefined && setRemoving(scope),
      menu: () => selection.cursor !== null && void navigate(`${LIST}/${selection.cursor}/menu`),
    };
    asked[command.kind]();
  };
  const onKey = (e: KeyboardEvent<HTMLElement>) => {
    const command = commandOf(e);
    // A space on a box or a button is theirs.
    if (command !== undefined && !(e.key === " " && e.target !== e.currentTarget)) {
      e.preventDefault();
      run(command, e.shiftKey);
    }
  };
  return { onKey, removing, setRemoving, confirm, undo, back, gone };
}

function Foot(p: { total: number; chosen: Selection }) {
  const t = useText();
  const lang = useLanguage();
  const count = grouped(p.chosen.all ? p.total : p.chosen.ids.size, lang);
  const text = p.chosen.all ? t("list.all_chosen", { count }) : p.chosen.ids.size > 0 ? t("list.chosen", { count }) : t("list.files", { count: p.total });
  return <footer className="list-foot num" aria-live="polite">{text}</footer>;
}

function Grid(p: { list: Page; mode: ListMode; layout: Layout; narrow: boolean; sort: string; filter: string; byFilter: boolean; setSort(key: string): void; say(code: string): void; onColumns(): void }) {
  const box = useRef<HTMLDivElement>(null);
  const { list } = p;
  const chosen = useSelection(list, p.byFilter);
  const { selection } = chosen;
  const t = useText();
  const act = useActions(list, p.say, chosen.click);
  const { rows, items, head } = useWindow(list, box, p.narrow);
  const commands = useCommands(list, chosen, p.filter, p.say);
  const at = list.indexOf(selection.cursor ?? "");
  useEffect(() => void (at !== undefined && rows.scrollToIndex(at)), [rows, at]);
  const tick = tickOf(selection.all, selection.ids.size, list.loaded().length);
  return (
    <>
    <div className="list-scroll" ref={box} tabIndex={0} aria-label={t("list.label")} onKeyDown={commands.onKey}>
      <div role="grid" aria-label={t("list.label")} aria-rowcount={list.total + 1} aria-multiselectable="true" className="list-grid" data-mode={p.mode} data-layout={p.layout.custom ? "chosen" : undefined} style={p.layout.custom ? ({ "--chosen": p.layout.tracks } as CSSProperties) : undefined}>
        <Head fields={p.layout.fields} sort={p.sort} all={tick} picker={p.layout.picker} setSort={p.setSort} selectAll={() => chosen.press(tick === true ? "escape" : "all", false)} onColumns={p.onColumns} />
        <div role="rowgroup" style={{ height: rows.getTotalSize(), position: "relative" }}>
          {items.map((v) => {
            const item = list.at(v.index);
            const place = { top: v.start - head, height: v.size };
            return item === undefined ? (
              <Waiting key={v.key} index={v.index} place={place} />
            ) : (
              <LiveRow key={item.id} item={item} mode={p.mode} ids={p.layout.ids} unit={p.layout.unit} index={v.index} place={place} selected={selection.all || selection.ids.has(item.id)} current={selection.cursor === item.id} act={act} />
            );
          })}
        </div>
      </div>
    </div>
    {commands.undo && <UndoNotice count={commands.undo.count} until={commands.undo.until} onUndo={() => void commands.back()} onGone={commands.gone} />}
    <Foot total={list.total} chosen={selection} />
    {commands.removing && (
      <RemoveDialog count={"ids" in commands.removing ? commands.removing.ids.length : list.total} everything={"filter" in commands.removing} onConfirm={(files) => void commands.confirm(files)} onClose={() => commands.setRemoving(undefined)} />
    )}
    </>
  );
}

type Link = ReturnType<typeof useConnection>;

// What shows instead of the rows: the engine is away, the list cannot be read, is being read, or has no row.
function insteadOf(list: Page, link: Link, filtered: boolean, add: () => void, clear: () => void): JSX.Element | undefined {
  if (link.state !== "open") {
    return <Offline retry={link.retry} />;
  }
  if (list.status === "failed") {
    return <Unreadable code={list.code} retry={list.reload} />;
  }
  if (list.status === "loading") {
    return <Ghosts />;
  }
  if (list.total === 0) {
    return filtered ? <NoMatch clear={clear} /> : <Empty add={add} />;
  }
  return undefined;
}

function Body(p: { list: Page; mode: ListMode; layout: Layout; filtered: boolean; filter: string; byFilter: boolean; add(): void; clear(): void; narrow: boolean; sort: string; setSort(key: string): void; say(code: string): void; onColumns(): void }) {
  const instead = insteadOf(p.list, useConnection(), p.filtered, p.add, p.clear);
  if (instead !== undefined) {
    return <div className="list-state">{instead}</div>;
  }
  return <Grid list={p.list} mode={p.mode} layout={p.layout} narrow={p.narrow} sort={p.sort} filter={p.filter} byFilter={p.byFilter} setSort={p.setSort} say={p.say} onColumns={p.onColumns} />;
}

/** V13: the downloads, 100 to a page, only the rows in view in the page. */
export function DownloadList(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const params = useSearchParams()[0];
  const q = params.get("q") ?? "";
  const filter = params.get("filter") ?? "";
  const [sort, setSort] = useState(DEFAULT_SORT);
  const [failed, setFailed] = useState<string>();
  const list = useDownloadList({ q, filter, sort });
  const narrow = useNarrow();
  const { preferences } = usePreferences();
  const link = useConnection();
  const [picker, setPicker] = useState(false);
  // The frame says the mode in the outlet context. Saved columns replace it once the preferences have arrived.
  const mode: ListMode = useOutletContext<{ mode: ListMode } | null>()?.mode ?? "simple";
  const layout = layoutOf(mode, preferences);
  const tools = toolIds(preferences);
  const running = firstRunning(list.loaded(), (id) => itemAt(list, id));
  return (
    <div className="list-view">
      {tools !== undefined && <ListToolbar ids={tools} running={running} off={link.state !== "open"} />}
      {failed !== undefined && (
        <Message tone="bad" icon={<Glyph name="warn" size={28} />} title={t("list.change_title")}>
          {t("list.change_failed", { code: failed })}
        </Message>
      )}
      <Body list={list} mode={mode} layout={layout} filtered={q !== "" || filter !== ""} filter={filter} byFilter={q === ""} add={() => void navigate(`${LIST}/add`)} clear={() => void navigate(LIST)} narrow={narrow} sort={sort} setSort={setSort} say={setFailed} onColumns={() => setPicker(true)} />
      {picker && <ColumnDialog onClose={() => setPicker(false)} />}
    </div>
  );
}
