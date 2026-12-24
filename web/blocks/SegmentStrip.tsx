import { bytes, useLanguage, useText } from "@xdownloader/design/i18n";
import type { Segment } from "./types.ts";
import "./blocks.css";

/** Place of a lane in the colours: first route-1, second route-2, the rest route-3. */
const LAST_PLAIN = 2;
/** A lane that is not in the list counts as a fourth one, so it is told apart by a pattern. */
const UNLISTED = 3;

function position(lanes: string[], lane: string): number {
  const at = lanes.indexOf(lane);
  return at < 0 ? UNLISTED : at;
}

function colour(at: number): string {
  return `var(--route-${Math.min(at, LAST_PLAIN) + 1})`;
}

function percent(part: number, size: number): string {
  return `${Math.min(Math.max(part, 0), size) / size * 100}%`;
}

function loadedBy(lane: string, segments: Segment[]): number {
  return segments.filter((s) => s.lane === lane).reduce((sum, s) => sum + s.done, 0);
}

function Piece(p: { s: Segment; size: number; at: number }) {
  const room = Math.min(p.s.done, p.size - p.s.start);
  return (
    <span
      data-lane={p.s.lane}
      className={p.at > LAST_PLAIN ? "strip-piece strip-pattern" : "strip-piece"}
      style={{ left: percent(p.s.start, p.size), width: percent(room, p.size), background: colour(p.at) }}
    />
  );
}

/** A map of the file: each loaded piece sits where it lies in the file, painted by its lane. */
export function SegmentStrip(p: { segments: Segment[]; size: number | null; lanes: string[] }) {
  const t = useText();
  const lang = useLanguage();
  if (p.size === null || p.size <= 0) {
    return (
      <div className="strip strip-moving" role="progressbar" aria-label={t("strip.unknown")} />
    );
  }
  const size = p.size;
  const label = p.lanes
    .map((lane) => t("strip.lane", { lane, done: bytes(loadedBy(lane, p.segments), lang) }))
    .join(", ");
  return (
    <div className="strip-block">
      <div className="strip" role="img" aria-label={label}>
        {p.segments.map((s) => (
          <Piece key={`${s.lane}-${s.start}`} s={s} size={size} at={position(p.lanes, s.lane)} />
        ))}
      </div>
      {p.lanes.length > 1 && (
        <ul className="strip-legend">
          {p.lanes.map((lane, at) => (
            <li key={lane}>
              <span className="strip-key" style={{ background: colour(at) }} /> {lane}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
