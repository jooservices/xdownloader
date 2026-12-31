import { Button, Checkbox } from "@mantine/core";
import { IconInfoCircle } from "@tabler/icons-react";
import { useCallback, useEffect, useState, type JSX } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { removeFiles, undoOperation, useConnection, useDownload, type Keep, type Scope } from "@xdownloader/data";
import { describeError } from "@xdownloader/design/errors";
import { useLanguage, useText, type Values } from "@xdownloader/design/i18n";
import { Dialog } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { Lost } from "./AddOne.tsx";
import {
  ASKING, afterRun, afterUndo, backToAsk, countOf, filesOf, hideUndo, idsOf, outcomeOf, readyOf, scopeOf, shownCount, shownSize, sumSizes,
  type Notice, type Phase, type Removal,
} from "./confirm-model.ts";
import "./ConfirmDelete.css";

const LIST = "/downloads";
const WIDTH = 480;
const NOT_READY = "engine.not_ready";

function useTarget(): { ids: string[]; scope: Scope | undefined; count: number } {
  const params = useSearchParams()[0];
  const ids = idsOf(params.get("ids"));
  const filter = (params.get("filter") ?? "").trim();
  return { ids, scope: scopeOf(ids, filter, params.get("all") === "1"), count: shownCount(ids, countOf(params.get("count"))) };
}

function useRemoval(): {
  removal: Removal;
  busy: boolean;
  run(scope: Scope, files: Keep): Promise<void>;
  undo(op: string): void;
  hide(): void;
  back(): void;
} {
  const [removal, setRemoval] = useState(ASKING);
  const [busy, setBusy] = useState(false);

  async function run(scope: Scope, files: Keep) {
    setBusy(true);
    const outcome = outcomeOf(await removeFiles(scope, files));
    setBusy(false);
    setRemoval((current) => afterRun(current, outcome));
  }

  async function undo(op: string) {
    setBusy(true);
    const saved = await undoOperation(op);
    setBusy(false);
    setRemoval((current) => afterUndo(current, saved));
  }

  return {
    removal,
    busy,
    run,
    undo: (op) => void undo(op),
    hide: () => setRemoval(hideUndo),
    back: () => setRemoval(backToAsk),
  };
}

function valuesFor(code: string): Values {
  return code === NOT_READY ? { part: "files", code } : { code };
}

function Fault(p: { code: string | undefined }) {
  const t = useText();
  if (p.code === undefined) {
    return null;
  }
  const found = describeError(p.code, valuesFor(p.code));
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t(found.entry.title, found.values)}>
      {t(found.entry.text, found.values)}
    </Message>
  );
}

function ForeverAsk() {
  const t = useText();
  const found = describeError("trash.unavailable");
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t(found.entry.title)}>
      {t(found.entry.text)}
    </Message>
  );
}

function UndoButton(p: { until: number; op: string; off: boolean; busy: boolean; undo(op: string): void; hide(): void }) {
  const t = useText();
  const { until, hide } = p;
  useEffect(() => {
    const timer = setTimeout(hide, Math.max(0, until - Date.now()));
    return () => clearTimeout(timer);
  }, [until, hide]);
  return (
    <Button variant="subtle" size="compact-sm" disabled={p.off || p.busy} onClick={() => p.undo(p.op)}>
      {t("list.undo")}
    </Button>
  );
}

function DoneLine(p: { notice: Notice; off: boolean; busy: boolean; undo(op: string): void; hide(): void }) {
  const t = useText();
  const text = p.notice.undone ? t("list.undone") : t("remove.done", { count: p.notice.count });
  return (
    <div role="status" className="remove-done">
      <span>{text}</span>
      {p.notice.until !== null && (
        <UndoButton until={p.notice.until} op={p.notice.op} off={p.off} busy={p.busy} undo={p.undo} hide={p.hide} />
      )}
    </div>
  );
}

function Ask(p: { trash: boolean; off: boolean; ready: boolean; size: string; setTrash(on: boolean): void }) {
  const t = useText();
  return (
    <div className="remove-form" data-ready={p.ready ? "" : undefined}>
      <Checkbox
        checked={p.trash}
        disabled={p.off}
        onChange={(event) => p.setTrash(event.currentTarget.checked)}
        label={t("remove.trash_box", { size: p.size })}
      />
      <p className="remove-note">
        <IconInfoCircle size={17} aria-hidden="true" />
        {t(p.trash ? "remove.trash_back" : "remove.stay")}
      </p>
    </div>
  );
}

function AskButton(p: { scope: Scope | undefined; trash: boolean; off: boolean; busy: boolean; run(scope: Scope, files: Keep): void }) {
  const t = useText();
  const label = t(p.trash ? "remove.with_files" : "remove.from_list");
  if (p.scope === undefined) {
    return (
      <Button color="var(--bad)" disabled>
        {label}
      </Button>
    );
  }
  const scope = p.scope;
  return (
    <Button color="var(--bad)" disabled={p.off || p.busy} onClick={() => p.run(scope, filesOf(p.trash))}>
      {label}
    </Button>
  );
}

function Foot(p: {
  phase: Phase;
  trash: boolean;
  off: boolean;
  busy: boolean;
  scope: Scope | undefined;
  ids: string[];
  close(): void;
  back(): void;
  run(scope: Scope, files: Keep): void;
}) {
  const t = useText();
  const cancel = () => (p.phase === "forever" ? p.back() : p.close());
  return (
    <>
      <Button variant="default" disabled={p.off || p.busy} onClick={cancel}>
        {t("remove.cancel")}
      </Button>
      {p.phase === "done" ? null : p.phase === "forever" ? (
        <Button color="var(--bad)" disabled={p.off || p.busy} onClick={() => p.run({ ids: p.ids }, "delete")}>
          {t("remove.forever")}
        </Button>
      ) : (
        <AskButton scope={p.scope} trash={p.trash} off={p.off} busy={p.busy} run={p.run} />
      )}
    </>
  );
}

function Watch(p: { id: string; onSize(id: string, size: number | null): void }) {
  const item = useDownload(p.id);
  const { id, onSize } = p;
  useEffect(() => {
    if (item !== undefined) {
      onSize(id, item.size);
    }
  }, [item, id, onSize]);
  return null;
}

function Watches(p: { ids: string[]; onSize(id: string, size: number | null): void }) {
  return (
    <>
      {p.ids.map((id) => (
        <Watch key={id} id={id} onSize={p.onSize} />
      ))}
    </>
  );
}

/** V28: remove one or many downloads, and say what happens to the files. /downloads/remove?ids=a,b */
export function ConfirmDelete(): JSX.Element {
  const t = useText();
  const language = useLanguage();
  const navigate = useNavigate();
  const off = useConnection().state !== "open";
  const { ids, scope, count } = useTarget();
  const [trash, setTrash] = useState(false);
  const [seen, setSeen] = useState<Record<string, number | null>>({});
  const note = useCallback((id: string, size: number | null) => {
    setSeen((current) => ({ ...current, [id]: size }));
  }, []);
  const removal = useRemoval();
  const close = () => void navigate(LIST);
  const phase = removal.removal.phase;
  const title = phase === "forever" ? t("remove.forever_ask") : t("remove.ask", { count });
  const size = shownSize(sumSizes(ids.map((id) => seen[id] ?? null)), language, t("add.size_unknown"));
  return (
    <Dialog
      title={title}
      size={WIDTH}
      onClose={close}
      footer={(
        <Foot
          phase={phase}
          trash={trash}
          off={off}
          busy={removal.busy}
          scope={scope}
          ids={removal.removal.foreverIds}
          close={close}
          back={removal.back}
          run={removal.run}
        />
      )}
    >
      {off && <Lost />}
      <Fault code={removal.removal.fault} />
      {removal.removal.notice && (
        <DoneLine notice={removal.removal.notice} off={off} busy={removal.busy} undo={removal.undo} hide={removal.hide} />
      )}
      {phase === "ask" && <Ask trash={trash} off={off} ready={readyOf(ids, seen)} size={size} setTrash={setTrash} />}
      {phase === "forever" && <ForeverAsk />}
      <Watches ids={ids} onSize={note} />
    </Dialog>
  );
}
