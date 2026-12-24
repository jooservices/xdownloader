import { useLanguage, useText, type Key } from "@xdownloader/design/i18n";
import type { JSX } from "react";
import { Icon, type IconName } from "./Icon.tsx";
import "./blocks.css";

export type SideCounts = { all: number; running: number; queued: number; paused: number; completed: number; attention: number };
export type Status = keyof SideCounts;
export type Place = { group: "status"; id: Status } | { group: "filter" | "page"; id: string };
export type Mode = "simple" | "full";

type Props = {
  /** Undefined while the engine has not said: then no number is drawn, never a false zero. */
  counts: SideCounts | undefined;
  filters: { id: string; name: string }[];
  pages: { id: string; label: string }[];
  active: Place | undefined;
  mode: Mode;
  disabled: boolean;
  onGo(place: Place): void;
  onMode(mode: Mode): void;
};

const STATUSES: [Status, Key, IconName][] = [
  ["all", "side.all", "list"],
  ["running", "state.running", "download"],
  ["queued", "state.queued", "clock"],
  ["paused", "state.paused", "pause"],
  ["completed", "state.completed", "check"],
  ["attention", "side.attention", "alert"],
];

type Row = { place: Place; icon: IconName; label: string; count?: number | undefined };

function Entry(p: { row: Row; props: Props }): JSX.Element {
  const { place } = p.row;
  const language = useLanguage();
  const on = p.props.active?.group === place.group && p.props.active.id === place.id;
  const count = p.row.count;
  const alert = place.id === "attention" && count !== undefined && count > 0;
  return (
    <li>
      <button type="button" className="side-item" aria-current={on ? "page" : undefined} disabled={p.props.disabled} onClick={() => p.props.onGo(place)}>
        <Icon name={p.row.icon} />
        <span className="side-label">{p.row.label}</span>
        {count !== undefined && (
          <span className={alert ? "side-count side-count-alert" : "side-count"}>{new Intl.NumberFormat(language === "vi" ? "vi-VN" : "en-US").format(count)}</span>
        )}
      </button>
    </li>
  );
}

function Section(p: { name: string; rows: Row[]; props: Props }): JSX.Element | null {
  if (p.rows.length === 0) {
    return null;
  }
  return (
    <section aria-label={p.name} className="side-section">
      <ul>
        {p.rows.map((row) => (
          <Entry key={`${row.place.group}:${row.place.id}`} row={row} props={p.props} />
        ))}
      </ul>
    </section>
  );
}

function ModeSwitch(p: Props): JSX.Element {
  const t = useText();
  const choices: [Mode, Key][] = [["simple", "side.simple"], ["full", "side.full"]];
  return (
    <div className="side-mode" role="group" aria-label={t("side.view")}>
      {choices.map(([mode, name]) => (
        <button key={mode} type="button" aria-pressed={p.mode === mode} disabled={p.disabled} onClick={() => p.onMode(mode)}>
          {t(name)}
        </button>
      ))}
    </div>
  );
}

/** The side list: states with their counts, pinned filters, pages, and the choice between simple and full. */
export function SideList(p: Props): JSX.Element {
  const t = useText();
  const states: Row[] = STATUSES.map(([id, name, icon]) => ({ place: { group: "status", id }, icon, label: t(name), count: p.counts?.[id] }));
  const filters: Row[] = p.filters.map((f) => ({ place: { group: "filter", id: f.id }, icon: "filter", label: f.name }));
  const pages: Row[] = p.pages.map((page) => ({ place: { group: "page", id: page.id }, icon: "page", label: page.label }));
  return (
    <nav className="side-list" aria-label={t("frame.menu")}>
      <Section name={t("side.status")} rows={states} props={p} />
      <Section name={t("side.filters")} rows={filters} props={p} />
      <Section name={t("side.more")} rows={pages} props={p} />
      <ModeSwitch {...p} />
    </nav>
  );
}
