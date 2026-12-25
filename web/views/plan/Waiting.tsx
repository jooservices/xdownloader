import { ActionIcon, Button } from "@mantine/core";
import { IconArrowDown, IconArrowUp } from "@tabler/icons-react";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import { putQueueOrder, useChanges, useDownloadList, type Download, type Queue } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Panel, Rows, Tag } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useRef, type JSX } from "react";
import { Ghosts, Unreadable } from "../downloads/ListStates.tsx";
import type { Report } from "./QueuePanel.tsx";
import { moved, priorityKey } from "./queues-model.ts";

function Nobody(): JSX.Element {
  const t = useText();
  return (
    <Message icon={<Glyph name="inbox" size={44} />} title={t("queues.empty_title")}>
      {t("queues.empty_text")}
    </Message>
  );
}

/** The waiting files of the chosen queue, the first to go on top. Up, Down and dragging write the new order with the queue's revision. */
export function Waiting(p: { queue: Queue; off: boolean; report: Report }): JSX.Element {
  const t = useText();
  const { queue, off } = p;
  const list = useDownloadList({ q: "", filter: `queue:${queue.id},state:queued`, sort: "place" });
  const change = useChanges();
  const dragging = useRef<number | undefined>(undefined);
  // While the list is read again after a change, the rows stay: the focus must not be lost with them.
  const last = useRef<Download[]>([]);
  if (list.status === "ready") {
    last.current = Array.from({ length: list.total }, (_, at) => list.at(at)).filter((one): one is Download => one !== undefined);
  }
  const items = last.current;

  async function reorder(from: number, to: number): Promise<void> {
    if (from === to || items[to] === undefined) {
      return;
    }
    const ids = moved(items.map((one) => one.id), from, to);
    const saved = await putQueueOrder(queue, ids);
    list.reload();
    p.report(saved, t("queues.moved", { name: items[from]!.name, place: to + 1, total: items.length }));
  }

  async function hurry(one: Download): Promise<void> {
    const saved = await change(one.id, { urgent: true });
    list.reload();
    p.report(saved, t("queues.urgent_done"));
  }

  const place = (item: Download) => items.indexOf(item);
  const columns = [
    {
      id: "file",
      title: t("queues.col_file"),
      cell: (item: Download) => (
        <span
          draggable={!off}
          onDragStart={(event) => {
            dragging.current = place(item);
            event.dataTransfer.setData("text/plain", item.id);
          }}
          onDragOver={(event) => event.preventDefault()}
          onDrop={(event) => {
            event.preventDefault();
            void reorder(dragging.current ?? place(item), place(item));
            dragging.current = undefined;
          }}
        >
          <span className="num quiet">{place(item) + 1}. </span>
          {item.name}
        </span>
      ),
    },
    { id: "priority", title: t("queues.col_priority"), cell: (item: Download) => <Tag tone={item.plan.priority > 0 ? "accent" : "plain"}>{t(priorityKey(item.plan.priority))}</Tag> },
    {
      id: "actions",
      title: "",
      cell: (item: Download) => (
        <span className="acts queue-acts">
          <ActionIcon variant="subtle" aria-label={`${t("queues.up")}: ${item.name}`} title={`${t("queues.up")}: ${item.name}`} disabled={off || place(item) === 0} onClick={() => void reorder(place(item), place(item) - 1)}>
            <IconArrowUp size={18} />
          </ActionIcon>
          <ActionIcon variant="subtle" aria-label={`${t("queues.down")}: ${item.name}`} title={`${t("queues.down")}: ${item.name}`} disabled={off || place(item) === items.length - 1} onClick={() => void reorder(place(item), place(item) + 1)}>
            <IconArrowDown size={18} />
          </ActionIcon>
          <Button size="compact-sm" variant="default" disabled={off} onClick={() => void hurry(item)}>
            {t("action.urgent")}
          </Button>
        </span>
      ),
    },
  ];
  const rows = <Rows label={t("queues.waiting_title")} items={items} columns={columns} empty={<Nobody />} />;
  const shown = list.status === "loading" && items.length === 0 ? <Ghosts /> : rows;
  return (
    <Panel flush title={t("queues.waiting_title")} hint={t("queues.waiting_hint")}>
      {list.status === "failed" ? <Unreadable code={list.code} retry={list.reload} /> : shown}
    </Panel>
  );
}
