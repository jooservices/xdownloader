import { Button, Select, Textarea } from "@mantine/core";
import { useEffect, useRef, useState, type JSX, type RefObject } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { useAdd, useConnection, useLanes, useProbe, useQueues, useRoots, type Probe, type Probing, type Queue, type Root } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Dialog } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { NO_MORE, addPath, curlFailure, isAccepted, isCurl, isLink, pickQueue, pickRoot, stepOf, toDraft, type More, type Step } from "./add-model.ts";
import { Found } from "./Found.tsx";
import { useQualityStep } from "./quality-step.ts";
import { MoreOptions } from "./MoreOptions.tsx";
import "./AddOne.css";

const LIST = "/downloads";
const WIDTH = 620;

// The buttons stay disabled until this is a file; so the two sends always have its probe.
// A file with no further question can start here; page, media, torrent and duplicate go to their own view first.
function fileOf(probing: Probing): Probe | undefined {
  return probing.state === "ready" && stepOf(probing.probe) === "none" ? probing.probe : undefined;
}

function fileNameOf(probing: Probing): string {
  return probing.state === "ready" ? probing.probe.name : "";
}

export function Lost() {
  const t = useText();
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("connection.lost")}>
      {t("connection.lost_text")}
    </Message>
  );
}

type Place = { root: string; queue: string };

function Where(p: { place: Place; roots: Root[]; queues: Queue[]; off: boolean; set(change: Partial<Place>): void }) {
  const t = useText();
  const { roots, queues } = p;
  return (
    <div className="add-cols">
      <Select
        label={t("add.save_to")}
        data={roots.map((root) => ({ value: root.id, label: root.path }))}
        value={pickRoot(roots, p.place.root)}
        allowDeselect={false}
        disabled={p.off}
        onChange={(value) => p.set({ root: String(value) })}
      />
      <Select
        label={t("add.queue")}
        data={queues.map((queue) => ({ value: queue.id, label: queue.name }))}
        value={pickQueue(queues, p.place.queue)}
        allowDeselect={false}
        disabled={p.off}
        onChange={(value) => p.set({ queue: String(value) })}
      />
    </div>
  );
}

function LinkField(p: { link: string; ok: boolean; off: boolean; focus: boolean; set(text: string): void }) {
  const t = useText();
  return (
    <Textarea
      data-autofocus={p.focus ? true : undefined}
      autosize
      minRows={1}
      maxRows={4}
      label={t("add.link")}
      description={t("add.link_hint")}
      value={p.link}
      disabled={p.off}
      error={p.link.trim() !== "" && !p.ok ? t("add.link_bad") : undefined}
      onChange={(e) => p.set(e.currentTarget.value)}
    />
  );
}

type AddFailure = { code: string; values?: Record<string, string> | undefined };
type Consent = { allow(): void; cancel(): void; disabled: boolean };

function ConsentActions(p: Consent) {
  const t = useText();
  return (
    <>
      <Button variant="default" size="xs" disabled={p.disabled} onClick={p.cancel}>
        {t("add.curl_consent_cancel")}
      </Button>
      <Button color="var(--bad)" size="xs" disabled={p.disabled} onClick={p.allow}>
        {t("add.curl_consent_allow")}
      </Button>
    </>
  );
}

export function Failed(p: {
  code: string | undefined;
  values?: Record<string, string> | undefined;
  consent?: Consent | undefined;
}) {
  const t = useText();
  if (p.code === undefined) {
    return null;
  }
  const curl = curlFailure(p.code, p.values);
  if (curl !== undefined) {
    const actions = p.consent === undefined ? undefined : <ConsentActions {...p.consent} />;
    return (
      <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t(curl.title)} actions={actions}>
        {t(curl.text, curl.values)}
      </Message>
    );
  }
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("add.failed_title")}>
      {t("add.failed", { code: p.code })}
    </Message>
  );
}

function AddFailed(p: {
  failed: AddFailure | undefined;
  quality: string | undefined;
  consent: Consent | undefined;
}) {
  return <Failed code={p.failed?.code ?? p.quality} values={p.failed?.values} consent={p.consent} />;
}

function Footer(p: { can: boolean; start: RefObject<HTMLButtonElement | null>; send(later: boolean): void }) {
  const t = useText();
  return (
    <>
      <Button variant="default" disabled={!p.can} onClick={() => p.send(true)}>
        {t("add.later")}
      </Button>
      <Button ref={p.start} disabled={!p.can} onClick={() => p.send(false)}>
        {t("add.now")}
      </Button>
    </>
  );
}

function Links(p: { go(path: string): void }) {
  const t = useText();
  return (
    <div className="add-links">
      <span>{t("add.many")}</span>
      <Button variant="subtle" size="compact-sm" onClick={() => p.go("many")}>
        {t("add.many_go")}
      </Button>
      <Button variant="subtle" size="compact-sm" onClick={() => p.go("scan")}>
        {t("add.scan")}
      </Button>
      <Button variant="subtle" size="compact-sm" onClick={() => p.go("")}>
        {t("design.close")}
      </Button>
    </div>
  );
}

/** The dialog that adds one link: /downloads/add, with the link in ?link= when it was pasted in the list. */
export function AddOne(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const pasted = useSearchParams()[0].get("link") ?? "";
  const [link, setLink] = useState(pasted);
  const [key] = useState(() => crypto.randomUUID());
  const [more, setMore] = useState<More>(NO_MORE);
  const [place, setPlace] = useState<Place>({ root: "", queue: "" });
  const [failed, setFailed] = useState<AddFailure>();
  const [consentLater, setConsentLater] = useState<boolean>();
  const [sending, setSending] = useState(false);
  const roots = useRoots().filter((root) => root.writable);
  const queues = useQueues();
  const lanes = useLanes();
  const add = useAdd();
  const off = useConnection().state !== "open";
  const ok = isAccepted(link);
  const probing = useProbe(isLink(link) ? link.trim() : "");
  const start = useRef<HTMLButtonElement>(null);
  const quality = useQualityStep(link, key);
  const file = fileOf(probing);
  const canStart = (isCurl(link) || file !== undefined) && !off && !sending;

  useEffect(() => {
    if (pasted !== "" && canStart) {
      start.current?.focus();
    }
  }, [canStart, pasted]);

  const go = (path: string) => void navigate(addPath(path, link));

  const next = (step: Exclude<Step, "none">) => (step === "quality" ? void quality.open() : go(step));

  function editLink(text: string) {
    setLink(text);
    setFailed(undefined);
    setConsentLater(undefined);
  }

  async function send(later: boolean, insecureTlsConsent = false) {
    const root = pickRoot(roots, place.root);
    const queue = pickQueue(queues, place.queue);
    setSending(true);
    setFailed(undefined);
    setConsentLater(undefined);
    const draft = toDraft({ link, probe: file, root, queue, more, later, insecureTlsConsent });
    const added = await add(draft, key, more.tags);
    setSending(false);
    if (added.kind === "added") {
      void navigate(LIST);
    } else {
      setFailed({ code: added.code, values: added.values });
      if (added.code === "curl.needs_consent") {
        setConsentLater(later);
      }
    }
  }

  const consent: Consent | undefined =
    consentLater === undefined
      ? undefined
      : {
          disabled: !canStart,
          allow: () => void send(consentLater, true),
          cancel: () => {
            setConsentLater(undefined);
            setFailed(undefined);
          },
        };

  return (
    <Dialog
      title={t("add.title")}
      size={WIDTH}
      onClose={() => go("")}
      footer={<Footer can={canStart} start={start} send={(later) => void send(later)} />}
    >
      {off && <Lost />}
      <AddFailed failed={failed} quality={quality.failed} consent={consent} />
      <LinkField link={link} ok={ok} off={off} focus={pasted === ""} set={editLink} />
      <Found probing={probing} go={next} busy={quality.busy} />
      <Where place={place} roots={roots} queues={queues} off={off} set={(change) => setPlace((now) => ({ ...now, ...change }))} />
      <MoreOptions
        more={more}
        set={(name, value) => setMore((now) => ({ ...now, [name]: value }))}
        lanes={lanes}
        off={off}
        placeholder={fileNameOf(probing)}
      />
      <Links go={go} />
    </Dialog>
  );
}
