import { Button, Checkbox } from "@mantine/core";
import { useEffect, useMemo, useRef, useState, type JSX } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { useAdd, useCapabilities, useConnection, useDownload, useOpenExisting, useProbe, useQueues, useRoots, type Probe, type Probing } from "@xdownloader/data";
import { KindIcon } from "@xdownloader/blocks/KindIcon.tsx";
import { useLanguage, useText } from "@xdownloader/design/i18n";
import { Choice, Dialog } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { NO_MORE, kindOf, pickQueue, pickRoot, sizeText, toDraft } from "./add-model.ts";
import { Failed, Lost } from "./AddOne.tsx";
import { copyName, dateText, pickWay, recall, remember, waysOf, type Way } from "./duplicate-model.ts";
import "./AddOne.css";
import "./Duplicate.css";

const LIST = "/downloads";
const WIDTH = 560;

const TEXT = {
  open: ["dup.open", "dup.open_text"],
  replace: ["dup.replace", "dup.replace_text"],
  rename: ["dup.copy", "dup.copy_text"],
} as const;

function Line(p: { probe: Probe; finished: string | null | undefined }) {
  const t = useText();
  const language = useLanguage();
  const size = p.probe.size === null ? t("add.size_unknown") : sizeText(p.probe.size, language);
  const sub = p.finished ? t("dup.done_on", { date: dateText(p.finished, language), size }) : size;
  return (
    <div className="add-found">
      <KindIcon kind={kindOf(p.probe)} />
      <div>
        <span className="strong">{p.probe.name}</span>
        <span className="sub num">{sub}</span>
      </div>
    </div>
  );
}

function Known(p: { probe: Probe; id: string }) {
  return <Line probe={p.probe} finished={useDownload(p.id)?.finished_at} />;
}

function Earlier(p: { probe: Probe }) {
  const id = p.probe.duplicate_of;
  return id === null ? <Line probe={p.probe} finished={null} /> : <Known probe={p.probe} id={id} />;
}

function Ways(p: { ways: Way[]; way: Way; name: string; off: boolean; set(way: Way): void }) {
  const t = useText();
  const group = useRef<HTMLDivElement>(null);
  useEffect(() => {
    group.current?.querySelector<HTMLElement>('[aria-checked="true"]')?.focus();
  }, [p.ways.length]);
  return (
    <fieldset className="dup-ways" disabled={p.off}>
      <div role="radiogroup" aria-label={t("dup.group")} className="stack" ref={group}>
        {p.ways.map((way) => (
          <Choice key={way} on={p.way === way} title={t(TEXT[way][0])} text={t(TEXT[way][1], { name: copyName(p.name) })} onPick={() => p.set(way)} />
        ))}
      </div>
    </fieldset>
  );
}

type Carry = { busy: boolean; failed: string | undefined; run(found: Probe): void };

// Does what the person chose: opens the earlier file, or sends the new download with on_duplicate.
function useCarry(link: string, way: Way, same: boolean): Carry {
  const navigate = useNavigate();
  const [failed, setFailed] = useState<string>();
  const [busy, setBusy] = useState(false);
  const roots = useRoots().filter((root) => root.writable);
  const queues = useQueues();
  const add = useAdd();
  const openExisting = useOpenExisting();
  const key = useMemo(() => crypto.randomUUID(), [way]);

  async function carryOn(found: Probe): Promise<string | undefined> {
    if (way === "open") {
      const opened = await openExisting(found.duplicate_of as string);
      return opened.kind === "failed" ? opened.code : undefined;
    }
    const draft = toDraft({ link, probe: found, root: pickRoot(roots, ""), queue: pickQueue(queues, ""), more: NO_MORE, later: false });
    const added = await add({ ...draft, on_duplicate: way }, key);
    return added.kind === "failed" ? added.code : undefined;
  }

  async function run(found: Probe) {
    setBusy(true);
    setFailed(undefined);
    remember(same ? way : undefined);
    const code = await carryOn(found);
    setBusy(false);
    if (code === undefined) {
      void navigate(LIST);
    } else {
      setFailed(code);
    }
  }

  return { busy, failed, run: (found) => void run(found) };
}

function Checking(p: { probing: Probing }) {
  const t = useText();
  if (p.probing.state === "loading") {
    return (
      <p role="status" className="quiet">
        {t("add.checking")}
      </p>
    );
  }
  if (p.probing.state !== "failed") {
    return null;
  }
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("add.failed_title")}>
      {t("add.probe_failed", { code: p.probing.code })}
    </Message>
  );
}

type Choice = { caps: string[]; ways: Way[]; way: Way; same: boolean; pick(way: Way): void; mark(same: boolean): void };

function useChoice(probe: Probe | undefined): Choice {
  const caps = useCapabilities()?.capabilities ?? [];
  const [picked, pick] = useState<Way>(() => recall() ?? "open");
  const [same, mark] = useState(() => recall() !== undefined);
  const ways = waysOf(caps.includes("downloads.content") && probe !== undefined && probe.duplicate_of !== null);
  return { caps, ways, way: pickWay(ways, picked), same, pick, mark };
}

function Chosen(p: { probe: Probe; choice: Choice; off: boolean }) {
  const t = useText();
  const { choice } = p;
  return (
    <>
      <Earlier probe={p.probe} />
      <Ways ways={choice.ways} way={choice.way} name={p.probe.name} off={p.off} set={choice.pick} />
      {choice.caps.includes("me.preferences") && (
        <Checkbox checked={choice.same} disabled={p.off} onChange={(e) => choice.mark(e.currentTarget.checked)} label={t("dup.same")} />
      )}
    </>
  );
}

/** The dialog for a link whose file is already there: /downloads/add/duplicate?link=... */
export function Duplicate(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const link = (useSearchParams()[0].get("link") ?? "").trim();
  const probing = useProbe(link);
  const off = useConnection().state !== "open";
  const probe = probing.state === "ready" ? probing.probe : undefined;
  const choice = useChoice(probe);
  const carry = useCarry(link, choice.way, choice.same);

  const footer = (
    <Button disabled={probe === undefined || off || carry.busy} onClick={() => probe && carry.run(probe)}>
      {t("dup.go")}
    </Button>
  );

  return (
    <Dialog title={t("dup.title")} size={WIDTH} onClose={() => void navigate(LIST)} footer={footer}>
      {off && <Lost />}
      <Failed code={carry.failed} />
      <Checking probing={probing} />
      {probe && <Chosen probe={probe} choice={choice} off={off} />}
    </Dialog>
  );
}
