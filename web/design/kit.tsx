import { Button, Checkbox, Drawer, Modal, UnstyledButton } from "@mantine/core";
import { useEffect, useState, type ReactNode } from "react";
import { useText } from "./i18n/index.ts";
import "./kit.css";

export type Tone = "plain" | "good" | "warn" | "bad" | "accent";

export function Tag(p: { tone?: Tone; children: ReactNode }) {
  return <span className={`tag tag-${p.tone ?? "plain"}`}>{p.children}</span>;
}

/** Every page has the same head and the same gutters. */
export function Page(p: {
  title: string;
  hint?: string;
  actions?: ReactNode;
  wide?: boolean;
  children: ReactNode;
}) {
  return (
    <div className="page" tabIndex={0} role="region" aria-label={p.title}>
      <div className={p.wide ? "page-in page-wide" : "page-in"}>
        <div className="page-head">
          <div>
            <h1>{p.title}</h1>
            {p.hint && <p>{p.hint}</p>}
          </div>
          {p.actions && <div className="acts">{p.actions}</div>}
        </div>
        {p.children}
      </div>
    </div>
  );
}

export function Panel(p: {
  title?: string;
  hint?: string;
  actions?: ReactNode;
  flush?: boolean;
  children: ReactNode;
}) {
  return (
    <section className={p.flush ? "panel panel-flush" : "panel"}>
      {(p.title || p.actions) && (
        <div className="panel-head">
          <div>
            {p.title && <h2>{p.title}</h2>}
            {p.hint && <p>{p.hint}</p>}
          </div>
          {p.actions && <div className="acts">{p.actions}</div>}
        </div>
      )}
      {p.children}
    </section>
  );
}

export function Facts(p: { items: [string, ReactNode][] }) {
  return (
    <dl className="facts">
      {p.items.map(([term, value]) => (
        <div key={term}>
          <dt>{term}</dt>
          <dd className="num">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

/** One table for every list that is not the download list. On a phone each row becomes a labelled card. */
export function Rows<T>(p: {
  items: T[];
  columns: { id: string; title: string; cell(item: T): ReactNode }[];
  empty: ReactNode;
  label: string;
}) {
  const t = useText();
  if (p.items.length === 0) {
    return <>{p.empty}</>;
  }
  return (
    <div className="rows-box" tabIndex={0} role="region" aria-label={p.label}>
      <table className="rows">
        <thead>
          <tr>
            {p.columns.map((c) => (
              <th key={c.id} scope="col">
                {c.title || <span className="sr">{t("design.actions")}</span>}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {p.items.map((item, i) => (
            <tr key={i}>
              {p.columns.map((c) => (
                <td key={c.id} data-h={c.title} className="num">
                  {c.cell(item)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** A setting is a name, a hint and one control that the view brings. */
export function Settings(p: {
  items: { id: string; label: string; hint?: string; control: ReactNode }[];
}) {
  return (
    <div className="settings">
      {p.items.map((s) => (
        <div className="setting" key={s.id}>
          <div>
            <span className="setting-name">{s.label}</span>
            {s.hint && <span className="setting-hint">{s.hint}</span>}
          </div>
          <div className="setting-control">{s.control}</div>
        </div>
      ))}
    </div>
  );
}

/** One way to change a thing the user made: the same form that created it. */
export function EditButton(p: { name: string; onEdit(): void }) {
  const t = useText();
  return (
    <Button
      size="compact-sm"
      variant="default"
      aria-label={`${t("design.edit")}: ${p.name}`}
      onClick={p.onEdit}
    >
      {t("design.edit")}
    </Button>
  );
}

interface OverProps {
  title: string;
  size?: number;
  onClose(): void;
  children: ReactNode;
  footer?: ReactNode;
}

function body(p: OverProps) {
  return (
    <>
      <div className="stack">{p.children}</div>
      {p.footer && <div className="over-foot">{p.footer}</div>}
    </>
  );
}

/** The parent mounts a dialog only while it is open, so the dialog itself hands the focus back when it goes. */
function useFocusBack() {
  useEffect(() => {
    const opener = document.activeElement as HTMLElement;
    return () => opener.focus();
  }, []);
}

function useOver(p: OverProps, closeLabel: string) {
  useFocusBack();
  return {
    opened: true,
    onClose: p.onClose,
    title: p.title,
    closeButtonProps: { "aria-label": closeLabel },
    classNames: { title: "over-title" },
    transitionProps: { duration: 0 },
  };
}

/** A dialog asks one thing and closes; it gives the focus back to what opened it. */
export function Dialog(p: OverProps) {
  const t = useText();
  const { opened, onClose, transitionProps } = useOver(p, t("design.close"));
  return (
    <Modal.Root opened={opened} onClose={onClose} transitionProps={transitionProps} size={p.size ?? 560} centered>
      <Modal.Overlay />
      <Modal.Content>
        <Modal.Header component="div">
          <Modal.Title className="over-title">{p.title}</Modal.Title>
          <Modal.CloseButton aria-label={t("design.close")} />
        </Modal.Header>
        <Modal.Body>{body(p)}</Modal.Body>
      </Modal.Content>
    </Modal.Root>
  );
}

/** A sheet edits something while the page stays visible. */
export function Sheet(p: OverProps) {
  const t = useText();
  return (
    <Drawer {...useOver(p, t("design.close"))} position="right" size={460}>
      {body(p)}
    </Drawer>
  );
}

export function Choice(p: {
  on: boolean;
  title: string;
  text?: string;
  icon?: ReactNode;
  onPick(): void;
}) {
  return (
    <UnstyledButton className="choice" role="radio" aria-checked={p.on} onClick={p.onPick}>
      {p.icon}
      <span>
        <strong>{p.title}</strong>
        {p.text && <span>{p.text}</span>}
      </span>
      <i className={p.on ? "tick tick-on" : "tick"}>
        {p.on && (
          <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
            <path d="M2 6.5l3 3 5-6" />
          </svg>
        )}
      </i>
    </UnstyledButton>
  );
}

export interface Pick {
  id?: string | number;
  name: string;
  label?: ReactNode;
  info: string;
  note?: string;
  depth?: number;
  on?: boolean;
  folder?: boolean;
}

function depthOf(p: Pick): number {
  return p.depth ?? 0;
}

/** The index of a folder and of everything below it. */
function branch(items: Pick[], i: number): number[] {
  const out = [i];
  const root = items[i];
  if (root?.folder) {
    for (let k = i + 1; k < items.length && depthOf(items[k] as Pick) > depthOf(root); k += 1) {
      out.push(k);
    }
  }
  return out;
}

function flipped(items: Pick[], on: ReadonlySet<number>, i: number): Set<number> {
  const next = new Set(on);
  const add = !next.has(i);
  branch(items, i).forEach((k) => (add ? next.add(k) : next.delete(k)));
  return next;
}

/** The same picker serves link lists, archives, torrents and crawled sites. */
export function Picker(p: {
  items: Pick[];
  label: string;
  chosen?: readonly number[];
  onChange(chosen: number[]): void;
}) {
  const t = useText();
  const all = p.items.map((_, i) => i);
  const [internal, setInternal] = useState<ReadonlySet<number>>(
    () => new Set(p.items.flatMap((x, i) => (x.on !== false ? [i] : []))),
  );
  const on: ReadonlySet<number> = p.chosen === undefined ? internal : new Set(p.chosen);
  const set = (next: ReadonlySet<number>) => {
    if (p.chosen === undefined) {
      setInternal(next);
    }
    p.onChange([...next].sort((a, b) => a - b));
  };
  return (
    <div className="picker" role="group" aria-label={p.label}>
      <div className="pick pick-all">
        <Checkbox
          label={t("design.select_all")}
          checked={on.size === all.length}
          indeterminate={on.size > 0 && on.size < all.length}
          onChange={() => set(on.size === all.length ? new Set() : new Set(all))}
        />
        <span className="num">
          {on.size} / {all.length}
        </span>
      </div>
      <div className="picks" tabIndex={0} role="region" aria-label={p.label}>
        {p.items.map((x, i) => (
          <div className="pick" key={x.id ?? i} style={{ paddingLeft: 12 + depthOf(x) * 22 }}>
            <Checkbox
              checked={on.has(i)}
              onChange={() => set(flipped(p.items, on, i))}
              label={x.label ?? x.name}
            />
            {x.note && <Tag>{x.note}</Tag>}
            <span className="num pick-info">{x.info}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

export function Line(p: { values: number[]; label: string; height?: number; unit: string }) {
  const height = p.height ?? 120;
  const top = Math.max(...p.values, 1) * 1.15;
  const steps = Math.max(p.values.length - 1, 1);
  const pts = p.values
    .map((v, i) => `${(i / steps) * 600},${height - (v / top) * height}`)
    .join(" ");
  return (
    <figure className="chart" aria-label={p.label}>
      <span className="num chart-top">
        {Math.round(top)} {p.unit}
      </span>
      <svg viewBox={`0 0 600 ${height}`} preserveAspectRatio="none" style={{ height }} aria-hidden="true">
        <path d={`M0 .5H600M0 ${height / 2}H600M0 ${height - 0.5}H600`} className="chart-grid" />
        <polygon points={`0,${height} ${pts} 600,${height}`} className="chart-area" />
        <polyline points={pts} className="chart-line" />
      </svg>
    </figure>
  );
}

export function Bars(p: { items: [string, number, string?][]; unit: string }) {
  const top = Math.max(...p.items.map((x) => x[1]));
  return (
    <div className="bars">
      {p.items.map(([name, value, colour]) => (
        <div key={name}>
          <span className="clip">{name}</span>
          <span className="bar-track">
            <i style={{ width: `${(value / top) * 100}%`, background: colour ?? "var(--accent)" }} />
          </span>
          <span className="num end">
            {value} {p.unit}
          </span>
        </div>
      ))}
    </div>
  );
}
