import { NumberInput, Select, Switch, TextInput } from "@mantine/core";
import { queueTarget, moduleTarget, useRoots, useSetting, type Setting, type SettingsTarget } from "@xdownloader/data";
import { useText, type Key } from "@xdownloader/design/i18n";
import { useState, type JSX } from "react";

export const core = moduleTarget("core");
export const library = moduleTarget("library");
export const torrent = moduleTarget("torrent");
export const main = queueTarget("main");

const NUMBER = 150;
const WIDE = 260;
const CHOICE = 230;

interface Field {
  target: SettingsTarget;
  field: string;
  name: Key;
}

/** A field that is saved alone, and the code of the last refusal. It is locked while the engine does not answer. */
function useField<T>(p: Field): { setting: Setting<T>; off: boolean; failed: string | null; commit(next: T): Promise<boolean> } {
  const setting = useSetting<T>(p.target, p.field);
  const [failed, setFailed] = useState<string | null>(null);
  const commit = async (next: T): Promise<boolean> => {
    const saved = await setting.save(next);
    setFailed(saved.kind === "failed" ? saved.code : saved.kind === "conflict" ? "revision.old" : null);
    return saved.kind === "saved";
  };
  return { setting, off: !setting.ready, failed, commit };
}

function Refusal(p: { code: string | null }): JSX.Element | null {
  const t = useText();
  return p.code === null ? null : (
    <span role="alert" className="setting-hint">
      {t("properties.failed", { code: p.code })}
    </span>
  );
}

/** A switch; it saves when it is switched. */
export function Flag(p: Field): JSX.Element {
  const t = useText();
  const { setting, off, failed, commit } = useField<boolean>(p);
  return (
    <>
      <Switch aria-label={t(p.name)} checked={setting.value === true} disabled={off} onChange={(e) => void commit(e.currentTarget.checked)} />
      <Refusal code={failed} />
    </>
  );
}

/** A choice from fixed values; it saves when one is picked. */
export function Pick(p: Field & { options: [string, Key][] }): JSX.Element {
  const t = useText();
  const { setting, off, failed, commit } = useField<string>(p);
  const data = p.options.map(([value, label]) => ({ value, label: t(label) }));
  return (
    <>
      <Select aria-label={t(p.name)} data={data} value={setting.value ?? null} disabled={off} allowDeselect={false} w={CHOICE} maw="100%" onChange={(value) => void commit(value as string)} />
      <Refusal code={failed} />
    </>
  );
}

/** The folder: one of the roots that the engine allows; the value is the id of the root. */
export function Folder(p: Field): JSX.Element {
  const t = useText();
  const roots = useRoots();
  const { setting, off, failed, commit } = useField<string>(p);
  const data = roots.map((root) => ({ value: root.id, label: root.path }));
  return (
    <>
      <Select aria-label={t(p.name)} data={data} value={setting.value ?? null} disabled={off} allowDeselect={false} w={WIDE} maw="100%" onChange={(value) => void commit(value as string)} />
      <Refusal code={failed} />
    </>
  );
}

/** Text that is saved when the field loses the focus; what was typed stays when the save fails. */
export function Line(p: Field): JSX.Element {
  const t = useText();
  const { setting, off, failed, commit } = useField<string>(p);
  const [draft, setDraft] = useState<string>();
  const leave = (): void => {
    if (draft === undefined || draft === setting.value) {
      setDraft(undefined);
    } else {
      void commit(draft).then((saved) => saved && setDraft(undefined));
    }
  };
  return (
    <>
      <TextInput aria-label={t(p.name)} value={draft ?? setting.value ?? ""} disabled={off} w={WIDE} maw="100%" onChange={(e) => setDraft(e.currentTarget.value)} onBlur={leave} />
      <Refusal code={failed} />
    </>
  );
}

/**
 * A whole number that is saved when the field loses the focus. `scale` is how many engine units make one shown unit;
 * `automatic` means that 0 is shown for, and sent as, null.
 */
export function Count(p: Field & { unit?: Key; scale?: number; automatic?: boolean }): JSX.Element {
  const t = useText();
  const scale = p.scale ?? 1;
  const { setting, off, failed, commit } = useField<number | null>(p);
  const [draft, setDraft] = useState<string | number>();
  const shown = setting.value === undefined ? "" : (setting.value ?? 0) / scale;
  const leave = (): void => {
    const next = typeof draft === "number" ? draft : undefined;
    if (next === undefined || next === shown) {
      setDraft(undefined);
    } else {
      void commit(p.automatic === true && next === 0 ? null : next * scale).then((saved) => saved && setDraft(undefined));
    }
  };
  return (
    <>
      <NumberInput aria-label={t(p.name)} value={draft ?? shown} min={0} allowDecimal={false} w={NUMBER} disabled={off} suffix={p.unit === undefined ? "" : ` ${t(p.unit)}`} onChange={setDraft} onBlur={leave} />
      <Refusal code={failed} />
    </>
  );
}
