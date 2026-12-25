import { Button, NumberInput, TextInput } from "@mantine/core";
import { createQueue, queueTarget, removeQueue, useSetting, type Queue } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Dialog } from "@xdownloader/design/kit";
import { useState, type JSX } from "react";
import type { Report } from "./QueuePanel.tsx";
import { BLANK, SPECS, type Field } from "./queues-model.ts";

type Props = { off: boolean; close(): void; report: Report };

function Name(p: { value: string; off: boolean; set(value: string): void }): JSX.Element {
  const t = useText();
  return <TextInput label={t("queues.name")} value={p.value} disabled={p.off} data-autofocus onChange={(event) => p.set(event.currentTarget.value)} />;
}

/** The form of a new queue: its name and its numbers; it is sent whole with POST /queues. */
export function CreateDialog(p: Props): JSX.Element {
  const t = useText();
  const [name, setName] = useState("");
  const [typed, setTyped] = useState<Record<Field, number | string>>(() => Object.fromEntries(SPECS.map((spec) => [spec.field, spec.show(BLANK[spec.field])])) as Record<Field, number | string>);
  async function save(): Promise<void> {
    const body = { ...BLANK, name: name.trim(), ...Object.fromEntries(SPECS.map((spec) => [spec.field, spec.send(typed[spec.field])])) };
    const saved = await createQueue(body);
    p.report(saved);
    if (saved.kind === "saved") {
      p.close();
    }
  }
  return (
    <Dialog
      title={t("queues.dialog_create")}
      onClose={p.close}
      footer={
        <>
          <Button variant="default" onClick={p.close}>
            {t("queues.cancel")}
          </Button>
          <Button disabled={p.off || name.trim() === ""} onClick={() => void save()}>
            {t("queues.save")}
          </Button>
        </>
      }
    >
      <div className="stack">
        <Name value={name} off={p.off} set={setName} />
        {SPECS.map((spec) => (
          <NumberInput key={spec.field} label={t(spec.label)} value={typed[spec.field]} min={0} disabled={p.off} onChange={(value) => setTyped((now) => ({ ...now, [spec.field]: value }))} />
        ))}
      </div>
    </Dialog>
  );
}

/** "Sửa": the name of a queue, and the way to delete it. Its other numbers are on its panel. */
export function EditDialog(p: Props & { queue: Queue }): JSX.Element {
  const t = useText();
  const setting = useSetting<string>(queueTarget(p.queue.id), "name");
  const [typed, setTyped] = useState<string>();
  const name = typed ?? p.queue.name;
  async function finish(job: Promise<Parameters<Report>[0]>): Promise<void> {
    const saved = await job;
    p.report(saved);
    if (saved.kind === "saved") {
      p.close();
    }
  }
  return (
    <Dialog
      title={t("queues.dialog_edit")}
      onClose={p.close}
      footer={
        <>
          <Button variant="default" onClick={p.close}>
            {t("queues.cancel")}
          </Button>
          <Button disabled={p.off || !setting.ready || name.trim() === ""} onClick={() => void finish(setting.save(name.trim()))}>
            {t("queues.save")}
          </Button>
        </>
      }
    >
      <div className="stack">
        <Name value={name} off={p.off} set={setTyped} />
        <p className="queue-hint">{t("queues.delete_hint")}</p>
        <Button variant="default" disabled={p.off} onClick={() => void finish(removeQueue(p.queue.id))}>
          {t("queues.delete")}
        </Button>
      </div>
    </Dialog>
  );
}
