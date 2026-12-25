import { Button, TextInput } from "@mantine/core";
import { useState, type JSX } from "react";
import { useChange, useConnection, useDownload, useDownloadLog, type Download, type LogEntry } from "@xdownloader/data";
import { describeError, isCode } from "@xdownloader/design/errors";
import { useLanguage, useText, type Values } from "@xdownloader/design/i18n";
import { Dialog, Panel, Rows, Tag } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import "./Log.css";

const clock = (language: string) => new Intl.DateTimeFormat(language, { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" });

// The words of the catalogue for one code, and the actions that go with it.
function useWords() {
  const t = useText();
  return (code: string, values: Values) => {
    const found = describeError(code, values);
    return { title: t(found.entry.title, found.values), text: t(found.entry.text, found.values), actions: found.entry.actions };
  };
}

function PasteLink(p: { id: string; off: boolean; close(): void }) {
  const t = useText();
  const words = useWords();
  const change = useChange(p.id);
  const [link, setLink] = useState("");
  const [refused, setRefused] = useState<string>();
  const [saving, setSaving] = useState(false);
  async function save() {
    setSaving(true);
    const saved = await change({ url: link.trim() });
    setSaving(false);
    if (saved.kind === "saved") {
      p.close();
    } else {
      setRefused(saved.kind === "conflict" ? "revision.old" : saved.code);
    }
  }
  const why = refused === undefined ? undefined : words(refused, {});
  return (
    <Dialog
      title={t("error.action.paste_link")}
      onClose={p.close}
      footer={
        <>
          <Button variant="default" onClick={p.close}>
            {t("properties.cancel")}
          </Button>
          <Button disabled={p.off || saving || link.trim() === ""} onClick={() => void save()}>
            {t("properties.save")}
          </Button>
        </>
      }
    >
      {why && (
        <Message tone="bad" icon={<Glyph name="warn" size={32} />} title={why.title}>
          {why.text}
        </Message>
      )}
      <TextInput label={t("properties.url")} value={link} onChange={(e) => setLink(e.currentTarget.value)} />
    </Dialog>
  );
}

function Fault(p: { download: Download; paste(): void }) {
  const t = useText();
  const words = useWords();
  const failure = p.download.failure ?? p.download.hold;
  if (!failure) {
    return null;
  }
  const said = words(failure.code, failure.values);
  const page = said.actions.includes("relink") ? p.download.page_url : null;
  return (
    <Panel title={said.title}>
      <p className="log-why">{said.text}</p>
      <div className="acts">
        {page && <Button onClick={() => window.open(page, "_blank", "noopener")}>{t("log.relink")}</Button>}
        {said.actions.includes("paste_link") && (
          <Button variant={page ? "default" : "filled"} onClick={p.paste}>
            {t("error.action.paste_link")}
          </Button>
        )}
      </div>
    </Panel>
  );
}

function Entries(p: { items: LogEntry[] }) {
  const t = useText();
  const time = clock(useLanguage());
  const words = useWords();
  const what = (entry: LogEntry) => {
    const known = isCode(entry.code);
    const text = known ? words(entry.code, entry.values).title : entry.code;
    return <Tag tone={known ? "bad" : "plain"}>{entry.count > 1 ? `${text} ×${String(entry.count)}` : text}</Tag>;
  };
  return (
    <Panel title={t("log.title")} flush>
      <Rows
        label={t("log.title")}
        items={p.items}
        empty={null}
        columns={[
          { id: "at", title: t("log.col_at"), cell: (entry) => time.format(new Date(entry.at)) },
          { id: "what", title: t("log.col_what"), cell: what },
        ]}
      />
    </Panel>
  );
}

function Ghosts() {
  const t = useText();
  return (
    <div className="log-view" role="status" aria-label={t("log.loading")}>
      <span className="log-ghost" />
      <span className="log-ghost" />
      <span className="log-ghost" />
    </div>
  );
}

function Lost(p: { retry(): void }) {
  const t = useText();
  return (
    <Message tone="bad" icon={<Glyph name="cloud_off" size={44} />} title={t("list.offline_title")} actions={<Button onClick={p.retry}>{t("list.reconnect")}</Button>}>
      {t("log.offline_text")}
    </Message>
  );
}

function Content(p: { download: Download | undefined; items: LogEntry[] | undefined; paste(): void }) {
  if (p.download === undefined || p.items === undefined) {
    return <Ghosts />;
  }
  return (
    <div className="log-view">
      <Fault download={p.download} paste={p.paste} />
      <Entries items={p.items} />
    </div>
  );
}

/** The log and errors tab of one download. */
export function Log(p: { id: string }): JSX.Element {
  const download = useDownload(p.id);
  const { state, retry } = useConnection();
  const items = useDownloadLog(p.id, `${String(download?.revision)} ${state}`);
  const [pasting, setPasting] = useState(false);
  const off = state !== "open";
  return (
    <>
      {off ? <Lost retry={retry} /> : <Content download={download} items={items} paste={() => setPasting(true)} />}
      {pasting && <PasteLink id={p.id} off={off} close={() => setPasting(false)} />}
    </>
  );
}
