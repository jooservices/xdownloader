import { Button } from "@mantine/core";
import { IconExternalLink, IconFolderOpen } from "@tabler/icons-react";
import { useState, type JSX } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { downloadContentUrl, useCapabilities, useConnection, useDownload, useRowActions, type Download } from "@xdownloader/data";
import { describeError } from "@xdownloader/design/errors";
import { useLanguage, useText, type Key } from "@xdownloader/design/i18n";
import { Dialog, Tag, type Tone } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { sizeText } from "./add-model.ts";
import { idsOf } from "./confirm-model.ts";
import { checkOf, offerOf, type Check } from "./finished-model.ts";
import { Lost } from "./AddOne.tsx";
import "./Finished.css";

const LIST = "/downloads";
const WIDTH = 520;
const OPENS = "system.open";
const CHECKS: Record<Check, { tone: Tone; text: Key }> = {
  checked: { tone: "good", text: "finished.checked" },
  wrong: { tone: "bad", text: "finished.wrong" },
  unchecked: { tone: "plain", text: "finished.unchecked" },
};

function Fault(p: { code: string | undefined }) {
  const t = useText();
  if (p.code === undefined) {
    return null;
  }
  const found = describeError(p.code);
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t(found.entry.title, found.values)}>
      {t(found.entry.text, found.values)}
    </Message>
  );
}

function Waiting(): JSX.Element {
  const t = useText();
  return (
    <div role="status" aria-label={t("finished.loading")} className="finished-ghost">
      <span className="finished-ghost-name" />
      <span className="finished-ghost-bar" />
    </div>
  );
}

function Notes(p: { item: Download }): JSX.Element {
  const t = useText();
  const language = useLanguage();
  const check = CHECKS[checkOf(p.item)];
  const why = offerOf(p.item).why;
  return (
    <div className="finished-notes">
      <span>{p.item.size === null ? t("add.size_unknown") : sizeText(p.item.size, language)}</span>
      <Tag tone={check.tone}>{t(check.text)}</Tag>
      {why !== null && <Tag tone="bad">{t(`finished.${why}`)}</Tag>}
    </div>
  );
}

function Acts(p: { item: Download; off: boolean; local: boolean; fail(code: string | undefined): void }): JSX.Element {
  const t = useText();
  const acts = useRowActions();
  const offer = offerOf(p.item);
  const { id } = p.item;
  async function open(what: "file" | "folder") {
    p.fail(undefined);
    const done = await acts.open(id, what);
    p.fail(done.kind === "failed" ? done.code : undefined);
  }
  return (
    <div className="finished-acts">
      {p.local ? (
        <>
          <Button leftSection={<IconExternalLink size={17} aria-hidden="true" />} disabled={p.off || !offer.file} onClick={() => void open("file")}>
            {t("action.open")}
          </Button>
          <Button variant="default" leftSection={<IconFolderOpen size={17} aria-hidden="true" />} disabled={p.off || !offer.folder} onClick={() => void open("folder")}>
            {t("action.open_folder")}
          </Button>
        </>
      ) : (
        <Button leftSection={<IconExternalLink size={17} aria-hidden="true" />} disabled={p.off || !offer.file} onClick={() => window.open(downloadContentUrl(id), "_blank", "noopener")}>
          {t("action.download_here")}
        </Button>
      )}
    </div>
  );
}

function Row(p: { id: string; off: boolean; local: boolean; fail(code: string | undefined): void }): JSX.Element {
  const item = useDownload(p.id);
  if (item === undefined) {
    return <Waiting />;
  }
  return (
    <li className="finished-row" data-ready="">
      <strong className="finished-name">{item.name}</strong>
      <Notes item={item} />
      <Acts item={item} off={p.off} local={p.local} fail={p.fail} />
    </li>
  );
}

function Empty(): JSX.Element {
  const t = useText();
  return (
    <Message icon={<span aria-hidden="true">✓</span>} title={t("finished.empty_title")}>
      {t("finished.empty_text")}
    </Message>
  );
}

/** V27: what to do with the files that have just finished: open, open the folder, or close. /downloads/finished?ids=a,b */
export function Finished(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const off = useConnection().state !== "open";
  const local = useCapabilities()?.capabilities.includes(OPENS) ?? false;
  const ids = idsOf(useSearchParams()[0].get("ids"));
  const [fault, setFault] = useState<string>();
  const close = () => void navigate(LIST);
  return (
    <Dialog
      title={ids.length === 0 ? t("finished.empty_title") : t("finished.title", { count: ids.length })}
      size={WIDTH}
      onClose={close}
      footer={<Button variant="default" onClick={close}>{t("design.close")}</Button>}
    >
      {off && <Lost />}
      <Fault code={fault} />
      {ids.length === 0 ? (
        <Empty />
      ) : (
        <ul className="finished-list">
          {ids.map((id) => (
            <Row key={id} id={id} off={off} local={local} fail={setFault} />
          ))}
        </ul>
      )}
    </Dialog>
  );
}
