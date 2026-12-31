import { Button, Switch, TextInput } from "@mantine/core";
import { deleteSavedFilter, updateSavedFilter, type FilterSaved, type SavedFilter } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Settings, Sheet } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useState, type JSX } from "react";

type Props = { filter: SavedFilter; off: boolean; onClose(): void };

function LostBanner(): JSX.Element {
  const t = useText();
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("connection.lost")}>
      {t("connection.lost_text")}
    </Message>
  );
}

/** Edit or delete a saved filter: PATCH /saved-filters/{id} and DELETE /saved-filters/{id}. */
export function SavedFilterSheet(p: Props): JSX.Element {
  const t = useText();
  const [name, setName] = useState(p.filter.name);
  const [query, setQuery] = useState(p.filter.filter);
  const [pinned, setPinned] = useState(p.filter.pinned);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string>();

  async function finish(job: Promise<FilterSaved>): Promise<void> {
    setBusy(true);
    setFailed(undefined);
    const result = await job;
    setBusy(false);
    if (result.kind === "saved") {
      p.onClose();
    } else {
      setFailed(result.code);
    }
  }

  const footer = (
    <>
      <Button
        color="var(--bad)"
        variant="light"
        className="filter-delete"
        disabled={p.off || busy}
        onClick={() => void finish(deleteSavedFilter(p.filter.id))}
      >
        {t("filter.delete")}
      </Button>
      <Button variant="default" disabled={busy} onClick={p.onClose}>
        {t("filter.cancel")}
      </Button>
      <Button
        disabled={p.off || busy || name.trim() === ""}
        onClick={() => void finish(updateSavedFilter(p.filter.id, { name: name.trim(), filter: query.trim(), pinned }))}
      >
        {t("filter.save")}
      </Button>
    </>
  );

  return (
    <Sheet title={t("filter.edit_title", { name: p.filter.name })} onClose={p.onClose} footer={footer}>
      <div className="filter-sheet stack">
        {p.off && <LostBanner />}
        {failed !== undefined && (
          <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("filter.failed_title")}>
            {t("filter.failed", { code: failed })}
          </Message>
        )}
        <TextInput label={t("filter.edit_name")} value={name} disabled={p.off} onChange={(e) => setName(e.currentTarget.value)} />
        <TextInput label={t("filter.edit_query")} value={query} disabled={p.off} onChange={(e) => setQuery(e.currentTarget.value)} />
        <Settings
          items={[
            {
              id: "pinned",
              label: t("filter.edit_pinned"),
              control: (
                <Switch
                  aria-label={t("filter.edit_pinned")}
                  checked={pinned}
                  disabled={p.off}
                  onChange={(e) => setPinned(e.currentTarget.checked)}
                />
              ),
            },
          ]}
        />
      </div>
    </Sheet>
  );
}
