import { Button, NumberInput, Select, Switch, Textarea } from "@mantine/core";
import { capturePolicyTarget, readMissedCaptures, useSetting, useConnection, type CaptureMiss, type CapturePolicy, type Saved } from "@xdownloader/data";
import { describeError } from "@xdownloader/design/errors";
import { useText, type Key, type Values } from "@xdownloader/design/i18n";
import { Dialog } from "@xdownloader/design/kit";
import { useEffect, useState, type JSX } from "react";
import type { SettingsPage, SettingsRow } from "../types.ts";

const NUMBER_WIDTH = 150;
const TEXT_WIDTH = 360;
const SELECT_WIDTH = 230;
const BYPASS: [CapturePolicy["bypass_key"], Key][] = [
  ["alt", "settings.capture.t13"],
  ["ctrl", "settings.capture.t14"],
  ["shift", "settings.capture.t15"],
];
const REASONS: Record<Exclude<CaptureMiss["reason"], "key" | "small">, Key> = {
  cookie: "settings.capture.miss.cookie",
  off: "settings.capture.miss.off",
  type: "settings.capture.miss.type",
  site: "settings.capture.miss.site",
  private: "settings.capture.miss.private",
  inline: "settings.capture.miss.inline",
  once: "settings.capture.miss.once",
  human_check: "settings.capture.miss.human_check",
  engine_off: "settings.capture.miss.engine_off",
};

interface Refusal {
  code: string;
  values: Values;
}

function row(id: string, label: Key, control: JSX.Element, hint?: Key): SettingsRow {
  return { id: `capture-${id}`, label, ...(hint !== undefined && { hint }), control };
}

function usePolicyField<T>(field: keyof CapturePolicy): { value: T | undefined; off: boolean; refusal: Refusal | null; save(next: T): Promise<boolean> } {
  const setting = useSetting<T>(capturePolicyTarget, field);
  const [refusal, setRefusal] = useState<Refusal | null>(null);
  async function save(next: T): Promise<boolean> {
    const result: Saved = await setting.save(next);
    if (result.kind === "saved") {
      setRefusal(null);
      return true;
    }
    setRefusal(result.kind === "conflict" ? { code: "revision.old", values: {} } : { code: result.code, values: result.values ?? {} });
    return false;
  }
  return { value: setting.value, off: !setting.ready, refusal, save };
}

function RefusalText(p: { refusal: Refusal | null }): JSX.Element | null {
  const t = useText();
  if (p.refusal === null) return null;
  const found = describeError(p.refusal.code, p.refusal.values);
  return <span role="alert" className="setting-hint">{t(found.entry.text, found.values)}</span>;
}

function Flag(p: { field: keyof CapturePolicy; name: Key }): JSX.Element {
  const t = useText();
  const policy = usePolicyField<boolean>(p.field);
  return <><Switch aria-label={t(p.name)} checked={policy.value === true} disabled={policy.off} onChange={(event) => void policy.save(event.currentTarget.checked)} /><RefusalText refusal={policy.refusal} /></>;
}

function sameList(left: string[], right: string[]): boolean {
  return left.length === right.length && left.every((value, index) => value === right[index]);
}

function parseList(text: string, field: "types" | "skip_sites"): string[] {
  const parts = field === "types" ? text.split(/[\n,]/) : text.split(/\r?\n/);
  return parts.map((item) => item.trim()).filter((item) => item !== "");
}

function ListField(p: { field: "types" | "skip_sites"; name: Key }): JSX.Element {
  const t = useText();
  const policy = usePolicyField<string[]>(p.field);
  const [draft, setDraft] = useState<string>();
  const separator = p.field === "types" ? ", " : "\n";
  const shown = policy.value?.join(separator) ?? "";
  const leave = (): void => {
    if (draft === undefined || sameList(parseList(draft, p.field), policy.value ?? [])) {
      setDraft(undefined);
      return;
    }
    void policy.save(parseList(draft, p.field)).then((saved) => saved && setDraft(undefined));
  };
  return <><Textarea aria-label={t(p.name)} value={draft ?? shown} autosize minRows={2} w={TEXT_WIDTH} maw="100%" disabled={policy.off} onChange={(event) => setDraft(event.currentTarget.value)} onBlur={leave} /><RefusalText refusal={policy.refusal} /></>;
}

function MinimumSize(): JSX.Element {
  const t = useText();
  const policy = usePolicyField<number>("min_bytes");
  const [draft, setDraft] = useState<string | number>();
  const shown = policy.value === undefined ? "" : policy.value / 1000;
  const leave = (): void => {
    const amount = typeof draft === "number" ? draft : Number(draft);
    if (draft === undefined || (typeof draft === "string" && draft.trim() === "") || !Number.isFinite(amount)) {
      setDraft(undefined);
      return;
    }
    const next = Math.max(0, Math.round(amount * 1000));
    if (next === policy.value) {
      setDraft(undefined);
      return;
    }
    void policy.save(next).then((saved) => saved && setDraft(undefined));
  };
  return <><NumberInput aria-label={t("settings.capture.t6")} value={draft ?? shown} min={0} allowDecimal={false} w={NUMBER_WIDTH} disabled={policy.off} suffix={` ${t("settings.capture.t7")}`} onChange={setDraft} onBlur={leave} /><RefusalText refusal={policy.refusal} /></>;
}

function BypassKey(): JSX.Element {
  const t = useText();
  const policy = usePolicyField<CapturePolicy["bypass_key"]>("bypass_key");
  const data = BYPASS.map(([value, label]) => ({ value, label: t(label) }));
  return <><Select aria-label={t("settings.capture.t12")} data={data} value={policy.value ?? null} disabled={policy.off} allowDeselect={false} w={SELECT_WIDTH} maw="100%" onChange={(value) => value !== null && void policy.save(value as CapturePolicy["bypass_key"])} /><RefusalText refusal={policy.refusal} /></>;
}

function missedReason(miss: CaptureMiss, minimum: number | undefined, bypass: CapturePolicy["bypass_key"] | undefined, t: ReturnType<typeof useText>): string {
  if (miss.reason === "small") return t("settings.capture.miss.small", { size: `${String((minimum ?? 512_000) / 1000)} KB` });
  if (miss.reason === "key") {
    const key = (bypass ?? "alt").toUpperCase();
    return t("settings.capture.miss.key", { key });
  }
  return t(REASONS[miss.reason]);
}

function MissedList(p: { minimum: number | undefined; bypass: CapturePolicy["bypass_key"] | undefined; close(): void }): JSX.Element {
  const t = useText();
  const [items, setItems] = useState<CaptureMiss[] | null>(null);
  const [failure, setFailure] = useState<Refusal | null>(null);
  useEffect(() => {
    let current = true;
    void readMissedCaptures().then(
      (rows) => current && setItems(rows),
      (error: unknown) => current && setFailure({ code: error instanceof Error ? error.message : "engine.unreachable", values: {} }),
    );
    return () => { current = false; };
  }, []);
  const content = failure !== null
    ? <RefusalText refusal={failure} />
    : items === null
      ? <p role="status">{t("settings.capture.miss.loading")}</p>
      : items.length === 0
        ? <p>{t("settings.capture.miss.empty")}</p>
        : <ul aria-label={t("settings.capture.miss.title")} className="capture-missed">{items.map((miss, index) => <li key={`${miss.at}-${String(index)}`}><strong>{miss.name || miss.site}</strong><span>{missedReason(miss, p.minimum, p.bypass, t)}</span></li>)}</ul>;
  return <Dialog title={t("settings.capture.miss.title")} onClose={p.close}>{content}</Dialog>;
}

function SeeMissed(): JSX.Element {
  const t = useText();
  const connection = useConnection();
  const minimum = usePolicyField<number>("min_bytes");
  const bypass = usePolicyField<CapturePolicy["bypass_key"]>("bypass_key");
  const [opened, setOpened] = useState(false);
  return <><Button variant="default" disabled={connection.state !== "open"} onClick={() => setOpened(true)}>{t("settings.capture.t20")}</Button>{opened && <MissedList minimum={minimum.value} bypass={bypass.value} close={() => setOpened(false)} />}</>;
}

/** V50 capture controls: each edit writes one field to the revisioned shared capture policy. */
export const v50: SettingsPage = {
  id: "capture",
  title: "settings.capture.title",
  words: ["settings.capture.t3", "settings.capture.t10", "settings.capture.t16", "settings.capture.hint", "settings.capture.clipboard"],
  groups: [
    {
      title: "settings.capture.t3",
      rows: [
        row("0-0", "settings.capture.t4", <Flag field="enabled" name="settings.capture.t4" />),
        row("0-1", "settings.capture.t5", <ListField field="types" name="settings.capture.t5" />),
        row("0-2", "settings.capture.t6", <MinimumSize />),
        row("0-3", "settings.capture.t8", <Flag field="take_inline" name="settings.capture.t8" />),
        row("0-4", "settings.capture.t9", <Flag field="private_windows" name="settings.capture.t9" />),
      ],
    },
    {
      title: "settings.capture.t10",
      rows: [
        row("1-0", "settings.capture.t11", <ListField field="skip_sites" name="settings.capture.t11" />),
        row("1-1", "settings.capture.t12", <BypassKey />),
      ],
    },
    {
      title: "settings.capture.t16",
      rows: [
        row("2-0", "settings.capture.t17", <Flag field="update_rules" name="settings.capture.t17" />, "settings.capture.t18"),
        row("2-1", "settings.capture.clipboard", <Flag field="clipboard" name="settings.capture.clipboard" />),
        row("2-2", "settings.capture.t19", <SeeMissed />),
      ],
    },
  ],
};
