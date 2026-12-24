import { Accordion, Checkbox, NumberInput, Select, TagsInput, TextInput } from "@mantine/core";
import type { Lane } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import type { More } from "./add-model.ts";

type Props = { more: More; set<K extends keyof More>(key: K, value: More[K]): void; lanes: Lane[]; off: boolean; placeholder: string };

/** Name, tags and the few things that change how this one file is loaded. */
export function MoreOptions(p: Props) {
  const t = useText();
  const { more, set, off } = p;
  const lanes = [{ value: "", label: t("properties.lane_auto") }, ...p.lanes.map((lane) => ({ value: lane.id, label: lane.name }))];
  return (
    <Accordion variant="contained">
      <Accordion.Item value="more">
        <Accordion.Control>{t("add.more")}</Accordion.Control>
        <Accordion.Panel>
          <div className="add-more">
            <TextInput
              label={t("add.name")}
              placeholder={p.placeholder}
              value={more.name}
              disabled={off}
              onChange={(e) => set("name", e.currentTarget.value)}
            />
            <TagsInput label={t("add.tags")} value={more.tags} disabled={off} onChange={(value) => set("tags", value)} />
            <NumberInput
              label={t("add.connections")}
              description={t("add.connections_hint")}
              value={more.connections}
              min={0}
              max={64}
              allowDecimal={false}
              disabled={off}
              onChange={(value) => set("connections", Number(value))}
            />
            <Select
              label={t("add.lane")}
              data={lanes}
              value={more.lane}
              allowDeselect={false}
              disabled={off}
              onChange={(value) => set("lane", String(value))}
            />
            <TextInput
              label={t("properties.checksum")}
              value={more.checksum}
              disabled={off}
              onChange={(e) => set("checksum", e.currentTarget.value)}
            />
            <Checkbox
              label={t("add.in_order")}
              checked={more.inOrder}
              disabled={off}
              onChange={(e) => set("inOrder", e.currentTarget.checked)}
            />
          </div>
        </Accordion.Panel>
      </Accordion.Item>
    </Accordion>
  );
}
