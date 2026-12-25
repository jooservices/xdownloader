import { Button, NumberInput, Switch } from "@mantine/core";
import { queueTarget, useSetting, type Queue, type Saved } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { EditButton, Settings } from "@xdownloader/design/kit";
import { useState, type JSX } from "react";
import { SPECS, type Spec } from "./queues-model.ts";

export const MAIN = "main";
export type Report = (saved: Saved, said?: string) => void;

const NUMBER = 150;

/** One number of a queue: what is typed stays until it is saved, and is saved when the field is left or Enter is pressed. */
function NumberField(p: { queue: Queue; spec: Spec; off: boolean; report: Report }): JSX.Element {
  const t = useText();
  const { spec } = p;
  const setting = useSetting<number | null>(queueTarget(p.queue.id), spec.field);
  const [typed, setTyped] = useState<number | string>();
  async function commit(): Promise<void> {
    if (typed === undefined) {
      return;
    }
    const saved = await setting.save(spec.send(typed));
    if (saved.kind === "saved") {
      setTyped(undefined);
    }
    p.report(saved);
  }
  const unit = spec.unit === undefined ? "" : ` ${spec.unit === "MB/s" ? spec.unit : t(spec.unit)}`;
  return (
    <NumberInput
      aria-label={`${t(spec.label)}: ${p.queue.name}`}
      value={typed ?? spec.show(setting.value)}
      min={0}
      w={NUMBER}
      suffix={unit}
      disabled={p.off || !setting.ready}
      onChange={setTyped}
      onBlur={() => void commit()}
      onKeyDown={(event) => event.key === "Enter" && void commit()}
    />
  );
}

function Running(p: { queue: Queue; off: boolean; report: Report }): JSX.Element {
  const t = useText();
  const setting = useSetting<boolean>(queueTarget(p.queue.id), "paused");
  const paused = setting.value ?? p.queue.paused;
  return <Switch className="queue-run" label={t("queues.running")} checked={!paused} disabled={p.off || !setting.ready} onChange={(event) => void setting.save(!event.currentTarget.checked).then((saved) => p.report(saved))} />;
}

/** One queue: its name (a press chooses it), its switch and its numbers. */
export function QueuePanel(p: { queue: Queue; chosen: boolean; off: boolean; report: Report; choose(): void; edit(): void; schedule(): void }): JSX.Element {
  const t = useText();
  const { queue, off, report } = p;
  const items: { id: string; label: string; hint?: string; control: JSX.Element }[] = SPECS.map((spec) => ({
    id: spec.field,
    label: t(spec.label),
    ...(spec.hint && { hint: t(spec.hint) }),
    control: <NumberField queue={queue} spec={spec} off={off} report={report} />,
  }));
  if (queue.id !== MAIN) {
    items.push({ id: "schedule", label: t("queues.schedule"), control: <Button variant="default" disabled={off} onClick={p.schedule}>{t("queues.open_schedule")}</Button> });
  }
  return (
    <section className={p.chosen ? "panel queue queue-on" : "panel queue"}>
      <div className="panel-head">
        <h2>
          <button type="button" className="queue-pick" aria-pressed={p.chosen} onClick={p.choose}>
            {queue.name}
          </button>
        </h2>
        <div className="acts">
          <Running queue={queue} off={off} report={report} />
          {queue.id !== MAIN && <EditButton name={queue.name} onEdit={p.edit} />}
        </div>
      </div>
      <Settings items={items} />
    </section>
  );
}
