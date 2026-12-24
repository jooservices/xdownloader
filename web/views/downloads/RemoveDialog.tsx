import { Button } from "@mantine/core";
import type { Keep } from "@xdownloader/data";
import { Choice, Dialog } from "@xdownloader/design/kit";
import { useLanguage, useText } from "@xdownloader/design/i18n";
import { useEffect, useState, type JSX } from "react";
import { grouped } from "./list-model.ts";

const WAYS: Keep[] = ["keep", "trash", "delete"];

/** V28: asks before downloads leave the list, and what happens to their files. */
export function RemoveDialog(p: { count: number; everything: boolean; onConfirm(files: Keep): void; onClose(): void }): JSX.Element {
  const t = useText();
  const lang = useLanguage();
  const [files, setFiles] = useState<Keep>("keep");
  const count = grouped(p.count, lang);
  return (
    <Dialog
      title={t("remove.title")}
      onClose={p.onClose}
      footer={
        <>
          <Button variant="default" onClick={p.onClose}>{t("remove.cancel")}</Button>
          <Button color="var(--bad)" data-autofocus onClick={() => p.onConfirm(files)}>{t("remove.confirm")}</Button>
        </>
      }
    >
      <p>{t(p.everything ? "remove.text_all" : "remove.text", { count })}</p>
      <div role="radiogroup" aria-label={t("remove.files")} className="stack">
        {WAYS.map((way) => (
          <Choice key={way} on={files === way} title={t(`remove.${way}`)} text={t(`remove.${way}_text`)} onPick={() => setFiles(way)} />
        ))}
      </div>
    </Dialog>
  );
}

/** What was removed, and for a few seconds the button that takes it back. */
export function UndoNotice(p: { count: number; until: number; onUndo(): void; onGone(): void }): JSX.Element {
  const t = useText();
  const lang = useLanguage();
  const { until, onGone } = p;
  useEffect(() => {
    const timer = setTimeout(onGone, Math.max(0, until - Date.now()));
    return () => clearTimeout(timer);
  }, [until, onGone]);
  return (
    <div role="status" className="list-undo">
      <span>{t("list.removed", { count: grouped(p.count, lang) })}</span>
      <Button variant="subtle" size="compact-sm" onClick={p.onUndo}>{t("list.undo")}</Button>
    </div>
  );
}
