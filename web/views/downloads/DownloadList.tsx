import { useVirtualizer } from "@tanstack/react-virtual";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import { ListRow } from "@xdownloader/blocks/ListRow.tsx";
import type { Fix, ListActions } from "@xdownloader/blocks/types.ts";
import { useChanges, useConnection, useDownload, useDownloadList, useProgress, type Download, type DownloadList as Page } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Message } from "@xdownloader/design/Message";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type JSX, type RefObject } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { Empty, Ghosts, NoMatch, Offline, Unreadable } from "./ListStates.tsx";
import {
  COLUMNS, DEFAULT_SORT, HEAD, HEAD_NARROW, LIST, NARROW, OVERSCAN, ROW, ROW_NARROW,
  ariaSort, between, nextSort, picked,
} from "./list-model.ts";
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

// Live data for one row: a change by an event, and the latest progress, wake only this row.
function LiveRow(p: { item: Download; index: number; place: Place; selected: boolean; act: ListActions }) {
  const stored = useDownload(p.item.id) ?? p.item;
  const progress = useProgress(p.item.id);
  return <ListRow item={stored} {...(progress ? { progress } : {})} index={p.index} selected={p.selected} top={p.place.top} height={p.place.height} act={p.act} />;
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

function Head(p: { sort: string; all: boolean | "some"; setSort(key: string): void; selectAll(): void }) {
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
      {COLUMNS.map((column) => (
        <div key={column.id} role="columnheader" className={`${column.extra ? "cell-extra end" : ""} col-${column.id}`} aria-sort={ariaSort(p.sort, column.sort)}>
          {column.sort === null ? (
            t(column.label)
          ) : (
            <button type="button" className="sorter" onClick={() => p.setSort(nextSort(p.sort, column.sort as string))}>
              {t(column.label)}
            </button>
          )}
        </div>
      ))}
      <div role="columnheader" className="cell-actions">
        <span className="sr">{t("list.more")}</span>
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
      menu: (id) => void navigate(`${LIST}/${id}/overview`),
    };
  }, [navigate, change, say, pick, list]);
}

function useSelection(list: Page) {
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set());
  const last = useRef<string | undefined>(undefined);
  const pick = useMemo(
    () => (id: string, range: boolean) => {
      const from = last.current === undefined ? undefined : list.indexOf(last.current);
      const to = list.indexOf(id);
      const ids = range && from !== undefined && to !== undefined ? between(from, to, (at) => list.at(at)?.id) : [];
      setChosen((old) => picked(old, ids, id));
      last.current = id;
    },
    [list],
  );
  const all = chosen.size === 0 ? false : chosen.size === list.loaded().length ? true : "some";
  const selectAll = () => setChosen(all === true ? new Set() : new Set(list.loaded()));
  return { chosen, pick, all: all as boolean | "some", selectAll };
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

function Grid(p: { list: Page; narrow: boolean; sort: string; setSort(key: string): void; say(code: string): void }) {
  const box = useRef<HTMLDivElement>(null);
  const { list } = p;
  const selection = useSelection(list);
  const t = useText();
  const act = useActions(list, p.say, selection.pick);
  const { rows, items, head } = useWindow(list, box, p.narrow);
  return (
    <>
    <div className="list-scroll" ref={box} tabIndex={0} aria-label={t("list.label")}>
      <div role="grid" aria-label={t("list.label")} aria-rowcount={list.total + 1} aria-multiselectable="true" className="list-grid">
        <Head sort={p.sort} all={selection.all} setSort={p.setSort} selectAll={selection.selectAll} />
        <div role="rowgroup" style={{ height: rows.getTotalSize(), position: "relative" }}>
          {items.map((v) => {
            const item = list.at(v.index);
            const place = { top: v.start - head, height: v.size };
            return item === undefined ? (
              <Waiting key={v.key} index={v.index} place={place} />
            ) : (
              <LiveRow key={item.id} item={item} index={v.index} place={place} selected={selection.chosen.has(item.id)} act={act} />
            );
          })}
        </div>
      </div>
    </div>
    <footer className="list-foot num">{t("list.files", { count: list.total })}</footer>
    </>
  );
}

type Link = ReturnType<typeof useConnection>;

// What shows instead of the rows: the engine is away, the list cannot be read, is being read, or has no row.
function insteadOf(list: Page, link: Link, filtered: boolean, add: () => void): JSX.Element | undefined {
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
    return filtered ? <NoMatch /> : <Empty add={add} />;
  }
  return undefined;
}

function Body(p: { list: Page; filtered: boolean; add(): void; narrow: boolean; sort: string; setSort(key: string): void; say(code: string): void }) {
  const instead = insteadOf(p.list, useConnection(), p.filtered, p.add);
  if (instead !== undefined) {
    return <div className="list-state">{instead}</div>;
  }
  return <Grid list={p.list} narrow={p.narrow} sort={p.sort} setSort={p.setSort} say={p.say} />;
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
  return (
    <div className="list-view">
      {failed !== undefined && (
        <Message tone="bad" icon={<Glyph name="warn" size={28} />} title={t("list.change_title")}>
          {t("list.change_failed", { code: failed })}
        </Message>
      )}
      <Body list={list} filtered={q !== "" || filter !== ""} add={() => void navigate(`${LIST}/add`)} narrow={narrow} sort={sort} setSort={setSort} say={setFailed} />
    </div>
  );
}
