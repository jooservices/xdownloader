import { Button } from "@mantine/core";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import { useConnection, useQueueBoard, type Board, type Queue } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Page } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useState, type JSX } from "react";
import { useNavigate } from "react-router";
import { Offline, Unreadable } from "../downloads/ListStates.tsx";
import { CreateDialog, EditDialog } from "./QueueDialog.tsx";
import { MAIN, QueuePanel, type Report } from "./QueuePanel.tsx";
import { chosenOf, noticeOf } from "./queues-model.ts";
import { Waiting } from "./Waiting.tsx";
import "./Queues.css";

const SCHEDULE = "/schedule";

function Loading(): JSX.Element {
  const t = useText();
  return (
    <div className="queue-ghosts" role="status" aria-label={t("list.loading")}>
      <div className="queue-ghost" />
      <div className="queue-ghost" />
      <div className="queue-ghost" />
    </div>
  );
}

type Place = { queues: readonly Queue[]; chosen: string; off: boolean; report: Report; choose(id: string): void; edit(queue: Queue): void };

function Ready(p: Place): JSX.Element {
  const navigate = useNavigate();
  const current = chosenOf(p.queues, p.chosen);
  return (
    <div className="stack">
      <div className="queue-cols">
        {p.queues.map((queue) => (
          <QueuePanel key={queue.id} queue={queue} chosen={queue.id === current.id} off={p.off} report={p.report} choose={() => p.choose(queue.id)} edit={() => p.edit(queue)} schedule={() => void navigate(SCHEDULE)} />
        ))}
      </div>
      <Waiting key={current.id} queue={current} off={p.off} report={p.report} />
    </div>
  );
}

// Nothing waits anywhere and there is only the main queue: the picture shows the empty state alone.
const isEmpty = (queues: readonly Queue[]): boolean => queues.length === 1 && queues.every((queue) => queue.waiting === 0);

function Body(p: Place & { board: Board }): JSX.Element {
  const t = useText();
  const { board } = p;
  if (board.status === "failed") {
    return <Unreadable code="engine.unreachable" retry={board.reload} />;
  }
  if (board.status === "loading") {
    return <Loading />;
  }
  return isEmpty(board.queues) ? (
    <Message icon={<Glyph name="inbox" size={44} />} title={t("queues.empty_title")}>
      {t("queues.empty_text")}
    </Message>
  ) : (
    <Ready {...p} queues={board.queues} />
  );
}

/** V30: the queues, their limits, and the waiting order of the chosen one. */
export function Queues(): JSX.Element {
  const t = useText();
  const { state, retry } = useConnection();
  const board = useQueueBoard();
  const [chosen, setChosen] = useState(MAIN);
  const [editing, setEditing] = useState<Queue | "new">();
  const [said, setSaid] = useState("");
  const [notice, setNotice] = useState("");
  const off = state !== "open";
  // Every change is followed by a new read: the revision and the counts must be the engine's.
  const report: Report = (saved, spoken = "") => {
    board.reload();
    setNotice(noticeOf(saved, t));
    setSaid(saved.kind === "saved" ? spoken : "");
  };
  const create = (
    <Button leftSection={<Glyph name="plus" size={17} />} onClick={() => setEditing("new")}>
      {t("queues.create")}
    </Button>
  );
  return (
    <Page title={t("queues.title")} hint={t("queues.hint")} actions={!off && board.status === "ready" ? create : undefined}>
      <div className="queue-sr" role="status" aria-live="polite">
        {said}
      </div>
      {notice !== "" && <p role="alert">{notice}</p>}
      {off && <Offline retry={retry} />}
      {/* Kept while the engine is lost, so that what was typed is still there when it is back. */}
      <div hidden={off}>
        <Body board={board} queues={board.queues} chosen={chosen} off={off} report={report} choose={setChosen} edit={setEditing} />
      </div>
      {editing === "new" && <CreateDialog off={off} close={() => setEditing(undefined)} report={report} />}
      {editing !== undefined && editing !== "new" && <EditDialog queue={editing} off={off} close={() => setEditing(undefined)} report={report} />}
    </Page>
  );
}
