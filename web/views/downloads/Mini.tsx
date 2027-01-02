import { Button, TextInput } from "@mantine/core";
import { useCallback, useEffect, useState, type DragEvent, type JSX } from "react";
import { createPortal } from "react-dom";
import { useAdd, useConnection, useDownloadList, usePreferences, useProgress, useSummary, type Download } from "@xdownloader/data";
import { describeError } from "@xdownloader/design/errors";
import { speed, useLanguage, useText, type SpeedUnit } from "@xdownloader/design/i18n";
import { Message } from "@xdownloader/design/Message";
import { Lost } from "../add/AddOne.tsx";
import { MINI_ROWS, MINI_SIZE, addAddress, dropText, linksOf, lookOf, percentOf } from "./mini-model.ts";
import "./Mini.css";

type Pip = { requestWindow(options: { width: number; height: number }): Promise<Window> };

const pipOf = (): Pip | undefined => (window as unknown as { documentPictureInPicture?: Pip }).documentPictureInPicture;

/** Gives the new window the look of the app: the theme on the page, the style sheets. */
function dress(into: Document): void {
  const look = lookOf(document);
  look.attributes.forEach(({ name, value }) => into.documentElement.setAttribute(name, value));
  look.links.forEach((href) => {
    const link = into.createElement("link");
    link.rel = "stylesheet";
    link.href = href;
    into.head.append(link);
  });
  look.styles.forEach((css) => {
    const style = into.createElement("style");
    style.textContent = css;
    into.head.append(style);
  });
}

/** The picture-in-picture window of the browser: where it is, and how to open and close it. Without the function of the browser there is nothing to open. */
function useFloat() {
  const [floating, setFloating] = useState<Window>();
  const [failed, setFailed] = useState(false);
  const supported = pipOf() !== undefined;
  const close = useCallback(() => {
    setFloating((now) => {
      now?.close();
      return undefined;
    });
  }, []);
  const open = useCallback(async () => {
    setFailed(false);
    try {
      const next = await (pipOf() as Pip).requestWindow(MINI_SIZE);
      dress(next.document);
      next.addEventListener("pagehide", () => setFloating(undefined));
      setFloating(next);
    } catch {
      setFailed(true);
    }
  }, []);
  useEffect(() => close, [close]);
  return { supported, failed, body: floating?.document.body, open, close };
}

/** The unit of speed the user chose; MB/s until the preferences are read. */
function useUnit(): SpeedUnit {
  return usePreferences().preferences?.speed_unit ?? "MB/s";
}

function Running(p: { item: Download }): JSX.Element {
  const t = useText();
  const language = useLanguage();
  const unit = useUnit();
  const live = useProgress(p.item.id);
  const percent = percentOf(live?.done ?? p.item.done, live ? live.size : p.item.size);
  return (
    <li className="mini-row">
      <strong className="mini-name">{p.item.name}</strong>
      <div className="bar-track" role="progressbar" aria-label={p.item.name} {...(percent === null ? {} : { "aria-valuenow": percent, "aria-valuemin": 0, "aria-valuemax": 100 })}>
        <i style={{ width: `${percent ?? 0}%`, background: "var(--route-1)" }} />
      </div>
      <span className="mini-meta">
        {percent === null ? t("mini.size_unknown") : `${percent}%`}
        {live && ` · ${speed(live.bytes_per_sec, unit, language)}`}
      </span>
    </li>
  );
}

function Files(): JSX.Element {
  const t = useText();
  const list = useDownloadList({ q: "", filter: "state:running", sort: "-added", limit: MINI_ROWS });
  if (list.status === "loading") {
    return <div role="status" aria-label={t("list.loading")} className="mini-ghosts"><span /><span /><span /></div>;
  }
  if (list.status === "failed") {
    return <p className="mini-note">{t("list.failed_text", { code: list.code })}</p>;
  }
  const items = Array.from({ length: Math.min(list.total, MINI_ROWS) }, (_, at) => list.at(at)).filter((item): item is Download => item !== undefined);
  if (items.length === 0) {
    return <p className="mini-note">{t("mini.idle")}</p>;
  }
  return <ul className="mini-list">{items.map((item) => <Running key={item.id} item={item} />)}</ul>;
}

function Total(): JSX.Element {
  const t = useText();
  const language = useLanguage();
  const unit = useUnit();
  const summary = useSummary();
  return (
    <p className="mini-speed" aria-label={t("mini.speed")}>
      <span>{t("mini.speed")}</span>
      <strong>{summary === undefined ? "—" : speed(summary.bytes_per_sec, unit, language)}</strong>
    </p>
  );
}

/** The links go to the add dialog of the app when the user asked to be asked, else straight to the engine. */
function useTake(): { take(text: string): Promise<void>; problem: string | undefined; added: number } {
  const { preferences } = usePreferences();
  const add = useAdd();
  const [problem, setProblem] = useState<string>();
  const [added, setAdded] = useState(0);
  async function take(text: string) {
    const links = linksOf(text);
    setAdded(0);
    if (links.length === 0) {
      setProblem("mini.not_link");
      return;
    }
    setProblem(undefined);
    if (preferences?.ask_before_adding ?? true) {
      window.open(addAddress(links), "_blank", "noopener");
      return;
    }
    const results = await Promise.all(links.map((url) => add({ url }, crypto.randomUUID())));
    const failed = results.find((result) => result.kind === "failed");
    setProblem(failed?.kind === "failed" ? failed.code : undefined);
    setAdded(results.filter((result) => result.kind === "added").length);
  }
  return { take, problem, added };
}

function Reason(p: { code: string }): JSX.Element {
  const t = useText();
  if (p.code === "mini.not_link") {
    return <p role="alert" className="mini-problem">{t("mini.not_link")}</p>;
  }
  const found = describeError(p.code);
  return <p role="alert" className="mini-problem">{t(found.entry.text, found.values)}</p>;
}

function Drop(p: { off: boolean }): JSX.Element {
  const t = useText();
  const { take, problem, added } = useTake();
  const [text, setText] = useState("");
  const [over, setOver] = useState(false);
  const drop = (event: DragEvent) => {
    event.preventDefault();
    setOver(false);
    if (!p.off) {
      void take(dropText(event.dataTransfer));
    }
  };
  async function send() {
    await take(text);
    setText("");
  }
  return (
    <div
      className={over ? "mini-drop mini-drop-over" : "mini-drop"}
      onDragOver={(event) => {
        event.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={drop}
    >
      <p>{t("mini.drop")}</p>
      <div className="mini-paste">
        <TextInput aria-label={t("mini.paste")} placeholder={t("mini.paste")} value={text} disabled={p.off} onChange={(event) => setText(event.currentTarget.value)} />
        <Button disabled={p.off || text.trim() === ""} onClick={() => void send()}>{t("mini.add")}</Button>
      </div>
      {problem !== undefined && <Reason code={problem} />}
      {added > 0 && <p role="status" className="mini-note">{t("mini.added", { count: added })}</p>}
    </div>
  );
}

/** The content of V05: the speed, the files running now and a place to drop links. */
export function MiniBody(): JSX.Element {
  const off = useConnection().state !== "open";
  return (
    <section className="mini-box" aria-label={useText()("mini.title")}>
      {off && <Lost />}
      <Total />
      <Files />
      <Drop off={off} />
    </section>
  );
}

/** V05: /mini shows the small window as a page, and where the browser has picture-in-picture it can float above other windows. */
export function Mini(): JSX.Element {
  const t = useText();
  const float = useFloat();
  return (
    <main className="mini-page">
      <header className="mini-head">
        <h1>{t("mini.title")}</h1>
        {float.supported && (
          <Button variant="default" onClick={() => void (float.body === undefined ? float.open() : float.close())}>
            {t(float.body === undefined ? "mini.float" : "mini.back")}
          </Button>
        )}
      </header>
      {float.failed && <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("mini.float_failed")}>{t("mini.float_failed_text")}</Message>}
      {float.body === undefined ? <MiniBody /> : <p className="mini-note">{t("mini.floating")}</p>}
      {float.body !== undefined && createPortal(<MiniBody />, float.body)}
    </main>
  );
}
