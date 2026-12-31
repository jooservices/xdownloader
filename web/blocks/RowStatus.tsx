import { speed, useLanguage, useText, type Key, type Values } from "@xdownloader/design/i18n";
import type { ReactNode } from "react";
import { Glyph, type GlyphName } from "./Glyph.tsx";
import { durationText, sizeText } from "./format.ts";
import type { Download, Failure, Fix, Progress, State } from "./types.ts";

type Known = { text: Key; fix: Fix; chip: Key };

/** The codes that have a sentence and one button. Any other code is shown as its code, without a button. */
const KNOWN: Record<string, Known> = {
  "source.link_expired": { text: "failure.source.link_expired", fix: "relink", chip: "chip.relink" },
  "disk.full": { text: "failure.disk.full", fix: "choose_folder", chip: "chip.choose_folder" },
  "assist.needs_consent": { text: "failure.assist.needs_consent", fix: "approve", chip: "chip.approve" },
  "source.human_check": { text: "failure.source.human_check", fix: "verify", chip: "chip.verify" },
};

type Tone = "bad" | "warn" | "good";
type Props = { item: Download; progress?: Progress; onFix(fix: Fix): void };

function Line(p: { tone?: Tone; glyph: GlyphName; children: ReactNode }) {
  return (
    <div className={p.tone === undefined ? "row-status" : `row-status row-status-${p.tone}`}>
      <Glyph name={p.glyph} size={16} />
      {p.children}
    </div>
  );
}

function percentOf(done: number, size: number | null): number | null {
  return size === null || size <= 0 ? null : Math.min(100, Math.floor((done / size) * 100));
}

function Stopped(p: { failure: Failure; tone: Tone; onFix(fix: Fix): void }) {
  const t = useText();
  const lang = useLanguage();
  const known = KNOWN[p.failure.code];
  const values: Values = { size: sizeText(Number(p.failure.values.missing_bytes ?? 0), lang), code: p.failure.code };
  const fallback = p.tone === "bad" ? "row.failed" : "row.held";
  return (
    <Line tone={p.tone} glyph={p.tone === "bad" ? "warn" : "sparkle"}>
      <span className="clip">{t(known?.text ?? fallback, values)}</span>
      {known && (
        <button type="button" className={`row-chip row-chip-${p.tone}`} onClick={() => p.onFix(known.fix)}>
          {t(known.chip)}
        </button>
      )}
    </Line>
  );
}

function Running(p: { done: number; size: number | null; live: Progress | undefined }) {
  const t = useText();
  const lang = useLanguage();
  const percent = percentOf(p.done, p.size);
  const left = p.live?.left_seconds ?? null;
  const total = p.size === null ? sizeText(p.done, lang) : `${sizeText(p.done, lang)} / ${sizeText(p.size, lang)}`;
  return (
    <div className="row-status num">
      {percent !== null && <strong>{percent}%</strong>}
      <span className="clip when-wide">{total}</span>
      {p.live && (
        <span className="clip when-narrow">
          {speed(p.live.bytes_per_sec, "MB/s", lang)}
          {left !== null && ` · ${t("row.left", { time: durationText(left, t) })}`}
        </span>
      )}
    </div>
  );
}

function Paused(p: { done: number; size: number | null }) {
  const t = useText();
  const lang = useLanguage();
  const percent = percentOf(p.done, p.size);
  const parts = [t("row.paused"), ...(percent === null ? [] : [`${percent}%`]), sizeText(p.done, lang)];
  return (
    <Line glyph="pause">
      <span className="clip num">{parts.join(" · ")}{p.size === null ? "" : ` / ${sizeText(p.size, lang)}`}</span>
    </Line>
  );
}

function Waiting(p: { text: Key }) {
  const t = useText();
  return (
    <Line glyph="clock">
      <span className="clip">{t(p.text)}</span>
    </Line>
  );
}

function Done(p: { checked: boolean; size: number | null }) {
  const t = useText();
  const lang = useLanguage();
  const text = t(p.checked ? "row.done_checked" : "row.done");
  const sized = p.size === null ? text : `${text} · ${sizeText(p.size, lang)}`;
  return (
    <Line tone="good" glyph="check">
      <span className="clip num">{sized}</span>
    </Line>
  );
}

type Context = { item: Download; live: Progress | undefined; done: number; size: number | null; onFix(fix: Fix): void };

const BY_STATE: Record<State, (c: Context) => ReactNode> = {
  held: (c) => (c.item.hold ? <Stopped failure={c.item.hold} tone="warn" onFix={c.onFix} /> : <Waiting text="row.queued" />),
  queued: () => <Waiting text="row.queued" />,
  running: (c) => <Running done={c.done} size={c.size} live={c.live} />,
  paused: (c) => <Paused done={c.done} size={c.size} />,
  completed: (c) => <Done checked={c.item.verified === "matched"} size={c.size} />,
  failed: (c) => (c.item.failure ? <Stopped failure={c.item.failure} tone="bad" onFix={c.onFix} /> : <Waiting text="state.failed" />),
};

/** The line under a download: what is happening, in words, and the one button that helps. */
export function RowStatus(p: Props) {
  const live = p.item.state === "completed" ? undefined : p.progress;
  const done = live?.done ?? p.item.done;
  const size = live ? live.size : p.item.size;
  return BY_STATE[p.item.state]({ item: p.item, live, done, size, onFix: p.onFix });
}
