import { bytes, speed, useLanguage, useText } from "@xdownloader/design/i18n";
import type { Download, Progress } from "./types.ts";

const MINUTE = 60;
const HOUR = 3600;

function two(n: number): string {
  return String(n).padStart(2, "0");
}

/** Time left as m:ss, or h:mm:ss from one hour on. */
export function leftText(seconds: number): string {
  const hours = Math.floor(seconds / HOUR);
  const minutes = Math.floor((seconds % HOUR) / MINUTE);
  const rest = two(seconds % MINUTE);
  return hours > 0 ? `${hours}:${two(minutes)}:${rest}` : `${minutes}:${rest}`;
}

/** Whole percent, never above 100; null when the size is not known. */
function percentOf(done: number, size: number | null): number | null {
  return size === null || size <= 0 ? null : Math.min(100, Math.floor((done / size) * 100));
}

function Live(p: { progress: Progress }) {
  const t = useText();
  const lang = useLanguage();
  const left = p.progress.left_seconds;
  return (
    <>
      <span>{speed(p.progress.bytes_per_sec, "MB/s", lang)}</span>
      {left !== null && <span>{t("row.left", { time: leftText(left) })}</span>}
    </>
  );
}

/** The line under a name: state, percent (only when the size is known), bytes, speed, time left. */
export function StatusLine(p: { item: Download; progress?: Progress }) {
  const t = useText();
  const lang = useLanguage();
  const live = p.item.state === "completed" ? undefined : p.progress;
  const done = live?.done ?? p.item.done;
  const size = live ? live.size : p.item.size;
  const percent = percentOf(done, size);
  return (
    <div className="status-line">
      <span>{t(`state.${p.item.state}`)}</span>
      {percent !== null && <span>{percent}%</span>}
      <span>
        {size !== null && size > 0
          ? t("row.of", { done: bytes(done, lang), size: bytes(size, lang) })
          : bytes(done, lang)}
      </span>
      {live && <Live progress={live} />}
    </div>
  );
}
