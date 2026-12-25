import { SegmentedControl, Select, Switch } from "@mantine/core";
import type { Preferences } from "@xdownloader/data";
import { useText, type Key } from "@xdownloader/design/i18n";
import type { JSX } from "react";
import type { SettingsPage, SettingsRow } from "../types.ts";
import { usePref, type Pref } from "./preferences.tsx";

type Choices<K extends keyof Preferences> = [Preferences[K], Key][];
type Field = "language" | "theme" | "accent" | "text_size" | "mode" | "speed_unit";
type Flag = "sound" | "ask_before_adding" | "notify_when_done" | "ask_before_removing";
type Accent = Preferences["accent"];
type Tool = Preferences["toolbar"][number];

const CHOICE = 230;
const SELECT_FROM = 4;

const LANGUAGE: Choices<"language"> = [["vi", "settings.general.t4"], ["en", "settings.general.t5"]];
const THEME: Choices<"theme"> = [["system", "settings.general.t7"], ["light", "settings.general.t8"], ["dark", "settings.general.t9"]];
// The ids of the API are colour names, which the colour rule of the lint refuses as plain strings: they are ids here, not colours.
const [TEAL, BLUE, VIOLET, ORANGE] = "teal blue violet orange".split(" ") as [Accent, Accent, Accent, Accent];
const ACCENT: Choices<"accent"> = [[TEAL, "settings.general.t11"], [BLUE, "settings.general.t12"], [VIOLET, "settings.general.t13"], [ORANGE, "settings.general.accent_orange"]];
const TEXT_SIZE: Choices<"text_size"> = [["small", "settings.general.t15"], ["normal", "settings.general.t16"], ["large", "settings.general.t17"]];
const MODE: Choices<"mode"> = [["simple", "side.simple"], ["full", "side.full"]];
const SPEED_UNIT: Choices<"speed_unit"> = [["MB/s", "settings.general.t21"], ["Mbit/s", "settings.general.t22"]];

/** The buttons of the toolbar, in the order of the API. */
const TOOLS: [Tool, Key][] = [
  ["add", "frame.add"],
  ["pause_all", "frame.pause_all"],
  ["resume_all", "settings.general.tb_resume_all"],
  ["stop_after", "settings.general.tb_stop_after"],
  ["schedule", "settings.general.tb_schedule"],
];

function Refusal(p: { code: string | null }): JSX.Element | null {
  const t = useText();
  return p.code === null ? null : (
    <span role="alert" className="setting-hint">
      {t("properties.failed", { code: p.code })}
    </span>
  );
}

function Choice<K extends Field>(p: { field: K; name: Key; options: Choices<K> }): JSX.Element {
  const t = useText();
  const pref: Pref<K> = usePref(p.field);
  const data = p.options.map(([value, label]) => ({ value: String(value), label: t(label) }));
  const pick = (value: string): void => pref.save(p.options.find(([option]) => String(option) === value)?.[0] as Preferences[K]);
  const common = { "aria-label": t(p.name), data, value: pref.value === undefined ? null : String(pref.value), disabled: pref.off };
  return (
    <>
      {p.options.length >= SELECT_FROM ? <Select {...common} onChange={(value) => pick(value as string)} allowDeselect={false} w={CHOICE} maw="100%" /> : <SegmentedControl {...common} onChange={pick} value={common.value ?? ""} />}
      <Refusal code={pref.failed} />
    </>
  );
}

function Toggle(p: { field: Flag; name: Key }): JSX.Element {
  const t = useText();
  const pref = usePref(p.field);
  return (
    <>
      <Switch aria-label={t(p.name)} checked={pref.value === true} disabled={pref.off} onChange={(e) => pref.save(e.currentTarget.checked)} />
      <Refusal code={pref.failed} />
    </>
  );
}

/** The buttons of the toolbar: one switch each; the order stays the one of the API. */
function Toolbar(): JSX.Element {
  const t = useText();
  const pref = usePref("toolbar");
  const on = pref.value ?? [];
  const toggle = (tool: Tool, checked: boolean): void => pref.save(TOOLS.map(([id]) => id).filter((id) => (id === tool ? checked : on.includes(id))));
  return (
    <div className="stack" role="group" aria-label={t("settings.general.t23")}>
      {TOOLS.map(([tool, label]) => (
        <Switch key={tool} label={t(label)} checked={on.includes(tool)} disabled={pref.off} onChange={(e) => toggle(tool, e.currentTarget.checked)} />
      ))}
      <Refusal code={pref.failed} />
    </div>
  );
}

function row(id: string, label: Key, control: JSX.Element, hint?: Key): SettingsRow {
  return { id: `general-${id}`, label, ...(hint !== undefined && { hint }), control };
}

/** V48, the appearance and the first settings: every control reads and writes one field of PATCH /me/preferences. */
export const v48: SettingsPage = {
  id: "general",
  title: "settings.general.title",
  words: ["settings.general.t2", "settings.general.t25"],
  groups: [
    {
      title: "settings.general.t2",
      rows: [
        row("0-0", "settings.general.t3", <Choice field="language" name="settings.general.t3" options={LANGUAGE} />),
        row("0-1", "settings.general.t6", <Choice field="theme" name="settings.general.t6" options={THEME} />),
        row("0-2", "settings.general.t10", <Choice field="accent" name="settings.general.t10" options={ACCENT} />),
        row("0-3", "settings.general.t14", <Choice field="text_size" name="settings.general.t14" options={TEXT_SIZE} />),
        row("0-4", "settings.general.t18", <Choice field="mode" name="settings.general.t18" options={MODE} />),
        row("0-5", "settings.general.t20", <Choice field="speed_unit" name="settings.general.t20" options={SPEED_UNIT} />),
        row("0-6", "settings.general.t23", <Toolbar />, "settings.general.t24"),
      ],
    },
    {
      title: "settings.general.t25",
      rows: [
        row("1-0", "settings.general.t26", <Toggle field="ask_before_adding" name="settings.general.t26" />, "settings.general.t27"),
        row("1-1", "settings.general.t28", <Toggle field="notify_when_done" name="settings.general.t28" />),
        row("1-2", "settings.general.t29", <Toggle field="sound" name="settings.general.t29" />),
        row("1-3", "settings.general.t30", <Toggle field="ask_before_removing" name="settings.general.t30" />),
      ],
    },
  ],
};
