import { Button, NumberInput, PasswordInput, SegmentedControl, Select, Switch, TextInput, Textarea } from "@mantine/core";
import { useConnection } from "@xdownloader/data";
import { useText, type Key } from "@xdownloader/design/i18n";
import { Tag } from "@xdownloader/design/kit";
import type { JSX } from "react";
import type { Spec } from "./catalogue-data.ts";

const WIDE = 260;
const NUMBER = 150;
const CHOICE = 230;

function Choice(p: { name: string; options: Key[]; value: number; off: boolean }): JSX.Element {
  const t = useText();
  const data = p.options.map((key, index) => ({ value: String(index), label: t(key) }));
  const common = { "aria-label": p.name, data, defaultValue: String(p.value), disabled: p.off };
  return p.options.length > 2 ? <Select {...common} allowDeselect={false} w={CHOICE} maw="100%" /> : <SegmentedControl {...common} />;
}

function Field(p: { name: string; spec: Spec; off: boolean }): JSX.Element {
  const t = useText();
  const { spec, name, off } = p;
  switch (spec.kind) {
    case "switch":
      return <Switch aria-label={name} defaultChecked={spec.on} disabled={off} />;
    case "number":
      return <NumberInput aria-label={name} defaultValue={spec.value} min={0} w={NUMBER} disabled={off} {...(spec.unit && { suffix: ` ${t(spec.unit)}` })} />;
    case "text":
      return spec.area ? <Textarea aria-label={name} defaultValue={spec.value} autosize minRows={2} w={WIDE} maw="100%" disabled={off} /> : <TextInput aria-label={name} defaultValue={spec.value} w={WIDE} maw="100%" disabled={off} />;
    case "choice":
      return <Choice name={name} options={spec.options} value={spec.value} off={off} />;
    case "action":
      return <Button variant="default" disabled={off}>{t(spec.label)}</Button>;
    case "note":
      return <Tag tone="good">{t(spec.label)}</Tag>;
    default:
      return <PasswordInput aria-label={name} w={WIDE} maw="100%" disabled={off} />;
  }
}

/** The control of one setting; it is locked while the engine does not answer, and keeps what was typed. */
export function Control(p: { name: Key; spec: Spec }): JSX.Element {
  const t = useText();
  const { state } = useConnection();
  return <Field name={t(p.name)} spec={p.spec} off={state !== "open"} />;
}
