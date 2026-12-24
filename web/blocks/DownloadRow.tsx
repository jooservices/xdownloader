import { useText } from "@xdownloader/design/i18n";
import { memo } from "react";
import { KindIcon } from "./KindIcon.tsx";
import { SegmentStrip } from "./SegmentStrip.tsx";
import { StatusLine } from "./StatusLine.tsx";
import type { Download, Progress, RowActions } from "./types.ts";
import "./blocks.css";

const LANE = "all";

type Props = { item: Download; progress?: Progress; selected: boolean; act: RowActions };

/** One download in the list. It is drawn again only when its own data, progress or selection change. */
export const DownloadRow = memo(function DownloadRow(p: Props) {
  const t = useText();
  const { item } = p;
  const done = p.progress?.done ?? item.done;
  const size = p.progress ? p.progress.size : item.size;
  return (
    <div className="download-row" role="row" aria-selected={p.selected}>
      <input
        type="checkbox"
        checked={p.selected}
        aria-label={t("row.select", { name: item.name })}
        onChange={() => p.act.toggle(item.id)}
      />
      <KindIcon kind={item.kind} />
      <div
        className="download-body"
        onClick={(e) => p.act.select(item.id, e.shiftKey)}
      >
        <strong>{item.name}</strong> <span>{item.site}</span>
        <SegmentStrip
          size={size}
          lanes={[LANE]}
          segments={[{ start: 0, end: done, done, lane: LANE }]}
        />
        <StatusLine item={item} {...(p.progress ? { progress: p.progress } : {})} />
      </div>
      <button type="button" aria-label={t("design.actions")} onClick={() => p.act.menu(item.id)}>
        …
      </button>
    </div>
  );
});
