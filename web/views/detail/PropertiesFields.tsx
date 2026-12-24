import { Accordion, Checkbox, NumberInput, Select, Slider, Textarea, TextInput } from "@mantine/core";
import { Settings } from "@xdownloader/design/kit";
import { useText, type Key } from "@xdownloader/design/i18n";
import type { Credential, Lane } from "@xdownloader/data";
import { NO_LIMIT, type Form, type Priority, type When } from "./properties-model.ts";
import "./Properties.css";

export type Fields = {
  form: Form;
  set<K extends keyof Form>(key: K, value: Form[K]): void;
  off: boolean;
  lanes: Lane[];
  credentials: Credential[];
};

const PRIORITIES: [Priority, Key][] = [
  ["1", "properties.priority_high"],
  ["0", "properties.priority_normal"],
  ["-1", "properties.priority_low"],
];

const WHEN: [When, Key][] = [
  ["nothing", "properties.when_nothing"],
  ["quit", "properties.when_quit"],
  ["sleep", "properties.when_sleep"],
  ["hibernate", "properties.when_hibernate"],
  ["shut_down", "properties.when_shut_down"],
];

export function Main(p: Fields) {
  const t = useText();
  const { form, set, off } = p;
  return (
    <>
      <TextInput
        label={t("properties.url")}
        description={t("properties.url_hint")}
        value={form.url}
        disabled={off}
        onChange={(e) => set("url", e.currentTarget.value)}
      />
      <div className="props-cols">
        <NumberInput
          label={t("properties.connections")}
          description={t("properties.connections_hint")}
          value={form.connections}
          min={0}
          max={64}
          allowDecimal={false}
          disabled={off}
          onChange={(value) => set("connections", Number(value))}
        />
        <Select
          label={t("properties.priority")}
          description={t("properties.priority_hint")}
          data={PRIORITIES.map(([value, key]) => ({ value, label: t(key) }))}
          value={form.priority}
          allowDeselect={false}
          disabled={off}
          onChange={(value) => set("priority", value as Priority)}
        />
      </div>
      <Limit {...p} />
    </>
  );
}

function Limit(p: Fields) {
  const t = useText();
  const name = t("properties.limit");
  const shown = (value: number) =>
    value >= NO_LIMIT ? t("properties.limit_none") : t("properties.limit_value", { value });
  return (
    <div className="props-limit">
      <span className="setting-name">{name}</span>
      <Slider
        thumbLabel={name}
        min={1}
        max={NO_LIMIT}
        value={p.form.limit}
        label={shown}
        disabled={p.off}
        marks={[
          { value: 5, label: "5" },
          { value: 50, label: t("properties.limit_value", { value: 50 }) },
          { value: NO_LIMIT, label: "∞" },
        ]}
        onChange={(value) => p.set("limit", value)}
      />
    </div>
  );
}

function Network(p: Fields) {
  const t = useText();
  const { form, set, off } = p;
  const lanes = [{ value: "", label: t("properties.lane_auto") }, ...p.lanes.map((l) => ({ value: l.id, label: l.name }))];
  const credentials = [
    { value: "", label: t("properties.credential_site") },
    ...p.credentials.map((c) => ({ value: c.id, label: `${c.site} (${c.user})` })),
  ];
  return (
    <Settings
      items={[
        {
          id: "lane",
          label: t("properties.lane"),
          control: (
            <Select aria-label={t("properties.lane")} data={lanes} value={form.lane} allowDeselect={false} disabled={off} onChange={(v) => set("lane", v as string)} />
          ),
        },
        {
          id: "proxy",
          label: t("properties.proxy"),
          control: <TextInput aria-label={t("properties.proxy")} value={form.proxy} disabled={off} onChange={(e) => set("proxy", e.currentTarget.value)} />,
        },
        {
          id: "credential",
          label: t("properties.credential"),
          control: (
            <Select aria-label={t("properties.credential")} data={credentials} value={form.credential} allowDeselect={false} disabled={off} onChange={(v) => set("credential", v as string)} />
          ),
        },
        {
          id: "headers",
          label: t("properties.headers"),
          control: <Textarea aria-label={t("properties.headers")} autosize minRows={2} value={form.headers} disabled={off} onChange={(e) => set("headers", e.currentTarget.value)} />,
        },
      ]}
    />
  );
}

function After(p: Fields) {
  const t = useText();
  const { form, set, off } = p;
  return (
    <Settings
      items={[
        {
          id: "checksum",
          label: t("properties.checksum"),
          control: <TextInput aria-label={t("properties.checksum")} value={form.checksum} disabled={off} onChange={(e) => set("checksum", e.currentTarget.value)} />,
        },
        {
          id: "stop",
          label: t("properties.stop_queue"),
          control: <Checkbox aria-label={t("properties.stop_queue")} checked={form.stopQueue} disabled={off} onChange={(e) => set("stopQueue", e.currentTarget.checked)} />,
        },
        {
          id: "when",
          label: t("properties.when_done"),
          control: (
            <Select aria-label={t("properties.when_done")} data={WHEN.map(([value, key]) => ({ value, label: t(key) }))} value={form.whenDone} allowDeselect={false} disabled={off} onChange={(v) => set("whenDone", v as When)} />
          ),
        },
        {
          id: "start",
          label: t("properties.start_at"),
          control: <TextInput aria-label={t("properties.start_at")} type="datetime-local" value={form.startAt} disabled={off} onChange={(e) => set("startAt", e.currentTarget.value)} />,
        },
        {
          id: "note",
          label: t("properties.note"),
          control: <Textarea aria-label={t("properties.note")} autosize minRows={2} value={form.note} disabled={off} onChange={(e) => set("note", e.currentTarget.value)} />,
        },
      ]}
    />
  );
}

export function More(p: Fields) {
  const t = useText();
  return (
    <Accordion variant="contained">
      <Accordion.Item value="network">
        <Accordion.Control>{t("properties.network")}</Accordion.Control>
        <Accordion.Panel>
          <Network {...p} />
        </Accordion.Panel>
      </Accordion.Item>
      <Accordion.Item value="after">
        <Accordion.Control>{t("properties.after")}</Accordion.Control>
        <Accordion.Panel>
          <After {...p} />
        </Accordion.Panel>
      </Accordion.Item>
    </Accordion>
  );
}
