import { speed, useLanguage, useText } from "@xdownloader/design/i18n";
import { memo, type ChangeEvent } from "react";
import { Glyph, type GlyphName } from "./Glyph.tsx";
import { KindIcon } from "./KindIcon.tsx";
import { RowStatus } from "./RowStatus.tsx";
import { SegmentStrip } from "./SegmentStrip.tsx";
import { durationText } from "./format.ts";
import type { Download, ListActions, ListMode, Progress } from "./types.ts";
import "./list.css";

const LANE = "all";

type Props = {
  item: Download;
  progress?: Progress;
  index: number;
  mode?: ListMode;
  selected: boolean;
  current?: boolean;
  top: number;
  height: number;
  act: ListActions;
};

function isGoing(item: Download): boolean {
  return item.state === "running" || item.state === "queued";
}

function Strip(p: { item: Download; done: number; size: number | null }) {
  const { item } = p;
  if (item.state === "completed") {
    return null;
  }
  const dim = item.state === "paused" || item.state === "failed" ? " row-dim" : "";
  if (item.state === "queued" || item.state === "held") {
    return <div className={`strip${dim}`} aria-hidden="true" />;
  }
  return (
    <div className={`row-strip${dim}`}>
      <SegmentStrip size={p.size} lanes={[LANE]} segments={[{ start: 0, end: p.done, done: p.done, lane: LANE }]} />
    </div>
  );
}

function Main(p: { item: Download; act: ListActions }) {
  const t = useText();
  const { item, act } = p;
  const play = !isGoing(item);
  const glyph: GlyphName = play ? "play" : "pause";
  if (item.state === "completed") {
    return (
      <button type="button" className="row-button" aria-label={t("action.download_here")} onClick={() => act.saveHere(item.id)}>
        <Glyph name="save_here" />
      </button>
    );
  }
  return (
    <button
      type="button"
      className="row-button"
      aria-label={t(play ? "action.resume" : "action.pause")}
      onClick={() => (play ? act.resume(item.id) : act.pause(item.id))}
    >
      <Glyph name={glyph} />
    </button>
  );
}

const NONE = "\u2014";

// The engine does not send the connections in use, the parts or the lane of a download yet: an em dash, never a made-up number.
function FullCells(p: { item: Download }) {
  return (
    <>
      <div role="gridcell" className="cell-extra num end">{NONE}</div>
      <div role="gridcell" className="cell-extra num end">{NONE}</div>
      <div role="gridcell" className="cell-extra">{NONE}</div>
      <div role="gridcell" className="cell-extra clip">{p.item.failure?.code ?? NONE}</div>
    </>
  );
}

function Numbers(p: { item: Download; live: Progress | undefined; full: boolean }) {
  const t = useText();
  const lang = useLanguage();
  const running = p.item.state === "running" && p.live !== undefined;
  const left = p.live?.left_seconds ?? null;
  return (
    <>
      <div role="gridcell" className="cell-extra num end">{running && p.live ? speed(p.live.bytes_per_sec, "MB/s", lang) : ""}</div>
      <div role="gridcell" className="cell-extra num end">{running && left !== null ? durationText(left, t) : ""}</div>
      {p.full && <FullCells item={p.item} />}
    </>
  );
}

/** One download of the list, drawn again only when its own data, progress or selection change. */
export const ListRow = memo(function ListRow(p: Props) {
  const t = useText();
  const { item, act } = p;
  const live = item.state === "completed" ? undefined : p.progress;
  const done = live?.done ?? item.done;
  const size = live ? live.size : item.size;
  const toggle = (e: ChangeEvent<HTMLInputElement>) => act.toggle(item.id, (e.nativeEvent as MouseEvent).shiftKey === true);
  return (
    <div
      role="row"
      className="list-row"
      aria-current={p.current === true ? "true" : undefined}
      aria-rowindex={p.index + 2}
      aria-selected={p.selected}
      data-index={p.index}
      data-state={item.state}
      style={{ height: p.height, transform: `translateY(${p.top}px)` }}
    >
      <div role="gridcell" className="cell-check">
        <input type="checkbox" className="check" checked={p.selected} aria-label={t("row.select", { name: item.name })} onChange={toggle} />
      </div>
      <div role="gridcell" className="cell-name">
        <span className="kind">
          <KindIcon kind={item.kind} />
        </span>
        <div className="names">
          <span className="clip file" title={item.name}>{item.name}</span>
          <span className="clip site">{item.site}</span>
        </div>
      </div>
      <div role="gridcell" className="cell-progress">
        <Strip item={item} done={done} size={size} />
        <RowStatus item={item} {...(live ? { progress: live } : {})} onFix={(fix) => act.fix(item.id, fix)} />
      </div>
      <Numbers item={item} live={live} full={p.mode === "full"} />
      <div role="gridcell" className="cell-actions">
        <Main item={item} act={act} />
        <button type="button" className="row-button" aria-haspopup="menu" aria-label={t("list.more")} onClick={() => act.menu(item.id)}>
          <Glyph name="dots" />
        </button>
      </div>
    </div>
  );
});
