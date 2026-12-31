import { Button, NumberInput, Select, Switch, TagsInput, TextInput } from "@mantine/core";
import {
  createSavedFilter, useCapabilities, useConnection, useSavedFilters, useTags,
  type SavedFilter,
} from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Dialog, Settings } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useState, type JSX } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { buildFilter, defaultFilterName, parseFilter, toMbInput, type AddedWithin, type FilterForm } from "./filter-model.ts";
import { SavedFilterSheet } from "./SavedFilterSheet.tsx";
import "./FilterPanel.css";

const LIST = "/downloads";

function Lost(): JSX.Element {
  const t = useText();
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("connection.lost")}>
      {t("connection.lost_text")}
    </Message>
  );
}

type SetField = <K extends keyof FilterForm>(key: K, value: FilterForm[K]) => void;

function Fields(p: { form: FilterForm; canTag: boolean; tagNames: string[]; off: boolean; set: SetField }): JSX.Element {
  const t = useText();
  const { form, off, set } = p;
  const addedOptions = [
    { value: "1d", label: t("filter.added_1d") },
    { value: "7d", label: t("filter.added_7d") },
    { value: "30d", label: t("filter.added_30d") },
    { value: "", label: t("filter.added_any") },
  ];
  return (
    <>
      <TagsInput label={t("filter.sites")} value={form.sites} disabled={off} onChange={(sites) => set("sites", sites)} />
      {p.canTag && (
        <TagsInput
          label={t("filter.tags")}
          placeholder={t("filter.tags_placeholder")}
          data={p.tagNames}
          value={form.tags}
          disabled={off}
          onChange={(tags) => set("tags", tags)}
        />
      )}
      <div className="filter-cols">
        <NumberInput
          label={t("filter.from")}
          suffix=" MB"
          min={0}
          value={form.sizeFromMb}
          disabled={off}
          onChange={(value) => set("sizeFromMb", toMbInput(value))}
        />
        <NumberInput
          label={t("filter.to")}
          suffix=" MB"
          min={0}
          placeholder={t("filter.no_limit")}
          value={form.sizeToMb}
          disabled={off}
          onChange={(value) => set("sizeToMb", toMbInput(value))}
        />
      </div>
      <Select
        label={t("filter.added_within")}
        data={addedOptions}
        value={form.addedWithin}
        allowDeselect={false}
        disabled={off}
        onChange={(value) => set("addedWithin", String(value) as AddedWithin)}
      />
    </>
  );
}

function Options(p: { form: FilterForm; saved: SavedFilter[]; off: boolean; set: SetField; onEdit(item: SavedFilter): void }): JSX.Element {
  const t = useText();
  const { form, off, set } = p;
  const items = [
    {
      id: "missing",
      label: t("filter.missing"),
      control: <Switch aria-label={t("filter.missing")} checked={form.missing} disabled={off} onChange={(e) => set("missing", e.currentTarget.checked)} />,
    },
    {
      id: "duplicate",
      label: t("filter.duplicate"),
      control: <Switch aria-label={t("filter.duplicate")} checked={form.duplicate} disabled={off} onChange={(e) => set("duplicate", e.currentTarget.checked)} />,
    },
    {
      id: "pin",
      label: t("filter.pin"),
      control: <Switch aria-label={t("filter.pin")} checked={form.pin} disabled={off} onChange={(e) => set("pin", e.currentTarget.checked)} />,
    },
    ...p.saved.map((item) => ({
      id: `saved-${item.id}`,
      label: t("filter.saved_item", { name: item.name }),
      control: (
        <Button variant="default" disabled={off} aria-label={`${t("design.edit")}: ${item.name}`} onClick={() => p.onEdit(item)}>
          {t("design.edit")}
        </Button>
      ),
    })),
  ];
  return (
    <>
      <Settings items={items} />
      {form.pin && (
        <TextInput
          label={t("filter.pin_name")}
          value={form.pinName}
          disabled={off}
          onChange={(e) => set("pinName", e.currentTarget.value)}
        />
      )}
    </>
  );
}

/** V14: Filter the download list by site, tag, size, age, missing/duplicate flags and saved filters. */
export function FilterPanel(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const initial = useSearchParams()[0].get("filter") ?? "";
  const [form, setForm] = useState<FilterForm>(() => parseFilter(initial));
  const [editing, setEditing] = useState<SavedFilter>();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string>();
  const canTag = useCapabilities()?.capabilities.includes("tags") === true;
  const tagNames = useTags(canTag).map((item) => item.name);
  const saved = useSavedFilters();
  const off = useConnection().state !== "open";

  const set: SetField = (key, value) => setForm((now) => ({ ...now, [key]: value }));
  const close = () => void navigate(LIST);

  async function apply(): Promise<void> {
    const filter = buildFilter(form, canTag);
    setFailed(undefined);
    if (form.pin) {
      setBusy(true);
      const created = await createSavedFilter({ name: defaultFilterName(form, filter), filter, pinned: true });
      setBusy(false);
      if (created.kind !== "saved") {
        setFailed(created.code);
        return;
      }
    }
    void navigate(filter === "" ? LIST : `${LIST}?filter=${encodeURIComponent(filter)}`);
  }

  const footer = (
    <>
      <Button variant="default" disabled={off || busy} onClick={close}>
        {t("filter.clear")}
      </Button>
      <Button disabled={off || busy} onClick={() => void apply()}>
        {t("filter.apply")}
      </Button>
    </>
  );

  return (
    <>
      <Dialog title={t("filter.title")} onClose={close} footer={footer}>
        <div className="filter-panel stack">
          {off && <Lost />}
          {failed !== undefined && (
            <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("filter.failed_title")}>
              {t("filter.failed", { code: failed })}
            </Message>
          )}
          <Fields form={form} canTag={canTag} tagNames={tagNames} off={off} set={set} />
          <Options form={form} saved={saved} off={off} set={set} onEdit={setEditing} />
        </div>
      </Dialog>
      {editing !== undefined && <SavedFilterSheet key={editing.id} filter={editing} off={off} onClose={() => setEditing(undefined)} />}
    </>
  );
}
