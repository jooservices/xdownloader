import { speed as format, useLanguage, useText, type SpeedUnit } from "@xdownloader/design/i18n";
import { useEffect, useRef, useState, type JSX } from "react";
import { Icon } from "./Icon.tsx";
import "./blocks.css";

const SAMPLES = 40;
const WIDTH = 120;
const HEIGHT = 30;

type Props = {
  speed: number;
  unit: SpeedUnit;
  limit: number | null;
  presets: (number | null)[];
  disabled: boolean;
  onLimit(limit: number | null): void;
};

/** The last seconds of the total speed, one sample each second. */
function useHistory(speed: number): number[] {
  const [past, setPast] = useState<number[]>(() => Array<number>(SAMPLES).fill(speed));
  const now = useRef(speed);
  now.current = speed;
  useEffect(() => {
    const timer = setInterval(() => setPast((old) => [...old.slice(1), now.current]), 1000);
    return () => clearInterval(timer);
  }, []);
  return past;
}

function line(past: number[]): string {
  const top = Math.max(...past, 1) * 1.1;
  return past.map((v, i) => `${(i / (SAMPLES - 1)) * WIDTH},${HEIGHT - (v / top) * (HEIGHT - 2)}`).join(" ");
}

function Sparkline(p: { past: number[] }): JSX.Element {
  const points = line(p.past);
  return (
    <svg className="meter-line-box" viewBox={`0 0 ${WIDTH} ${HEIGHT}`} aria-hidden="true">
      <polygon points={`0,${HEIGHT} ${points} ${WIDTH},${HEIGHT}`} className="meter-area" />
      <polyline points={points} className="meter-line" />
    </svg>
  );
}

/** Closes the list with Escape or a click outside, and gives the focus back to the button. */
function useDismiss(open: boolean, close: () => void) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) {
      return undefined;
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        close();
        box.current?.querySelector<HTMLElement>(".meter")?.focus();
      }
    };
    const onPress = (e: MouseEvent) => box.current?.contains(e.target as Node) || close();
    document.addEventListener("keydown", onKey);
    document.addEventListener("mousedown", onPress);
    return () => {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("mousedown", onPress);
    };
  }, [open, close]);
  return box;
}

/** Total speed now, in the unit of the user, with the speed limit one click away. */
export function SpeedMeter(p: Props): JSX.Element {
  const t = useText();
  const language = useLanguage();
  const past = useHistory(p.speed);
  const [opened, setOpened] = useState(false);
  const open = opened && !p.disabled;
  const box = useDismiss(open, () => setOpened(false));
  const main = format(p.speed, p.unit, language);
  const other = format(p.speed, p.unit === "MB/s" ? "Mbit/s" : "MB/s", language);
  const second = p.limit === null ? other : t("speed.up_to", { value: format(p.limit, p.unit, language) });
  // The two figures sit against each other in the button, so the name joins them the same way.
  const name = `${t("speed.title")}: ${main}${second}. ${t("speed.limit")}`;
  return (
    <div className="meter-box" ref={box}>
      <button
        type="button"
        className="meter"
        disabled={p.disabled}
        aria-expanded={open}
        aria-controls="speed-limits"
        aria-label={name}
        onClick={() => setOpened(!open)}
      >
        <Sparkline past={past} />
        <span className="meter-text">
          <strong>{main}</strong>
          <span>{second}</span>
        </span>
        <Icon name="chevron" size={16} />
      </button>
      {open && (
        <ul id="speed-limits" className="meter-list" aria-label={t("speed.limit")}>
          {p.presets.map((preset) => (
            <li key={preset ?? "none"}>
              <button
                type="button"
                aria-pressed={preset === p.limit}
                onClick={() => {
                  setOpened(false);
                  p.onLimit(preset);
                }}
              >
                {preset === null ? t("speed.no_limit") : format(preset, p.unit, language)}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
