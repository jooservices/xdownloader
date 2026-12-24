import { Button } from "@mantine/core";
import { useState, type JSX } from "react";
import { useNavigate, useParams } from "react-router";
import { useChange, useConnection, useCredentials, useDownload, useLanes, type Download } from "@xdownloader/data";
import { useText, type Key } from "@xdownloader/design/i18n";
import { Dialog, Rows } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { Main, More } from "./PropertiesFields.tsx";
import { toChange, toForm, type Form } from "./properties-model.ts";
import "./Properties.css";

const LIST = "/downloads";

const FIELDS: [keyof Form, Key][] = [
  ["url", "properties.url"],
  ["connections", "properties.connections"],
  ["priority", "properties.priority"],
  ["limit", "properties.limit"],
  ["lane", "properties.lane"],
  ["proxy", "properties.proxy"],
  ["credential", "properties.credential"],
  ["headers", "properties.headers"],
  ["checksum", "properties.checksum"],
  ["stopQueue", "properties.stop_queue"],
  ["whenDone", "properties.when_done"],
  ["startAt", "properties.start_at"],
  ["note", "properties.note"],
];

type Problem = { kind: "conflict" } | { kind: "failed"; text: string } | { kind: "bad"; key: Key } | undefined;

function Lost() {
  const t = useText();
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("connection.lost")}>
      {t("connection.lost_text")}
    </Message>
  );
}

function Conflict(p: { mine: Form; theirs: Form; was: Form; adopt(): void }) {
  const t = useText();
  const items = FIELDS.filter(([key]) => p.theirs[key] !== p.was[key]);
  const text = (form: Form, key: keyof Form) => String(form[key]);
  return (
    <section className="props-conflict" role="alert">
      <h3>{t("properties.conflict_title")}</h3>
      <p>{t("properties.conflict_text")}</p>
      <Rows
        label={t("properties.conflict_title")}
        items={items}
        empty={null}
        columns={[
          { id: "field", title: t("properties.conflict_field"), cell: ([, label]) => t(label) },
          { id: "mine", title: t("properties.conflict_mine"), cell: ([key]) => text(p.mine, key) },
          { id: "theirs", title: t("properties.conflict_theirs"), cell: ([key]) => text(p.theirs, key) },
        ]}
      />
      <div>
        <Button variant="default" onClick={p.adopt}>
          {t("properties.use_new")}
        </Button>
      </div>
    </section>
  );
}

function Notice(p: { problem: Problem; mine: Form; theirs: Form; was: Form; adopt(): void }) {
  const t = useText();
  const { problem } = p;
  if (problem === undefined) {
    return null;
  }
  if (problem.kind === "conflict") {
    return <Conflict mine={p.mine} theirs={p.theirs} was={p.was} adopt={p.adopt} />;
  }
  const text = problem.kind === "failed" ? problem.text : t(problem.key);
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("properties.failed_title")}>
      {text}
    </Message>
  );
}

function Editor(p: { download: Download; off: boolean; close(): void }) {
  const t = useText();
  const change = useChange(p.download.id);
  const [was, setWas] = useState(() => toForm(p.download));
  const [form, setForm] = useState(was);
  const [problem, setProblem] = useState<Problem>();
  const [saving, setSaving] = useState(false);
  const fields = {
    form,
    set: <K extends keyof Form>(key: K, value: Form[K]) => setForm((now) => ({ ...now, [key]: value })),
    off: p.off,
    lanes: useLanes(),
    credentials: useCredentials(),
  };
  const adopt = () => {
    const theirs = toForm(p.download);
    setWas(theirs);
    setForm(theirs);
    setProblem(undefined);
  };
  async function save() {
    const built = toChange(form, was, p.download);
    if ("bad" in built) {
      setProblem({ kind: "bad", key: built.bad });
      return;
    }
    setSaving(true);
    const saved = await change(built.change);
    setSaving(false);
    if (saved.kind === "saved") {
      p.close();
    } else {
      setProblem(saved.kind === "conflict" ? saved : { kind: "failed", text: t("properties.failed", { code: saved.code }) });
    }
  }
  return (
    <Dialog
      title={t("properties.title")}
      onClose={p.close}
      footer={
        <>
          <Button variant="default" onClick={p.close}>
            {t("properties.cancel")}
          </Button>
          <Button disabled={p.off || saving} onClick={() => void save()}>
            {t("properties.save")}
          </Button>
        </>
      }
    >
      {p.off && <Lost />}
      <Notice problem={problem} mine={form} theirs={toForm(p.download)} was={was} adopt={adopt} />
      <Main {...fields} />
      <More {...fields} />
    </Dialog>
  );
}

/** The settings of one download, opened by address: /downloads/:id/settings. */
export function Properties(): JSX.Element {
  const t = useText();
  const id = useParams<{ id: string }>().id as string;
  const navigate = useNavigate();
  const download = useDownload(id);
  const off = useConnection().state !== "open";
  const close = () => void navigate(LIST);
  if (download === undefined) {
    return (
      <Dialog title={t("properties.title")} onClose={close}>
        {off && <Lost />}
      </Dialog>
    );
  }
  return <Editor key={id} download={download} off={off} close={close} />;
}
