import { Button } from "@mantine/core";
import { IconFile, IconFolder } from "@tabler/icons-react";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import {
  addLinks, readTree, useAdd, useConnection, useEntries, useRemoteBoard, useRoots,
  type Entries, type EntryFailure, type Remote, type RemoteEntry,
} from "@xdownloader/data";
import { useLanguage, useText } from "@xdownloader/design/i18n";
import { Dialog, EditButton, Page, Panel, Rows } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useState, type JSX } from "react";
import { sizeText } from "../add/add-model.ts";
import { Unreadable } from "../downloads/ListStates.tsx";
import { MANY_FILES, crumbs, fileLink, folderLinks, hostKeyOf, remoteTitle, shortDate } from "./browse-model.ts";
import { HostKeyRefusal } from "./HostKeyDialog.tsx";
import { RemoteForm } from "./RemoteForm.tsx";
import { useWords } from "./words.ts";
import "./Browse.css";

type Notice = { text: string; bad: boolean };

function Waiting(): JSX.Element {
  const t = useText();
  return (
    <div className="browse-ghosts" role="status" aria-label={t("list.loading")}>
      <div />
      <div />
      <div />
    </div>
  );
}

function Crumbs(p: { path: string; open(path: string): void }): JSX.Element {
  const t = useText();
  const list = crumbs(p.path);
  return (
    <nav className="browse-crumbs" aria-label={t("browse.path_label")}>
      <ol>
        {list.map((crumb, at) => (
          <li key={crumb.path}>
            {at === list.length - 1 ? <span aria-current="page">{crumb.name}</span> : <button type="button" onClick={() => p.open(crumb.path)}>{crumb.name}</button>}
          </li>
        ))}
      </ol>
    </nav>
  );
}

type ListProps = { entries: Extract<Entries, { status: "ready" }>; working: boolean; off: boolean; open(path: string): void; download(entry: RemoteEntry): void };

function Listing(p: ListProps): JSX.Element {
  const t = useText();
  const language = useLanguage();
  const items = [...p.entries.items.filter((entry) => entry.folder), ...p.entries.items.filter((entry) => !entry.folder)];
  const empty = <Message icon={<Glyph name="inbox" size={44} />} title={t("browse.folder_empty_title")}>{t("browse.folder_empty_text")}</Message>;
  const columns = [
    {
      id: "name",
      title: t("browse.col_name"),
      cell: (entry: RemoteEntry) =>
        entry.folder ? (
          <button type="button" className="browse-name" aria-label={t("browse.open_folder", { name: entry.name })} disabled={p.off} onClick={() => p.open(entry.path)}>
            <IconFolder size={18} stroke={1.6} aria-hidden />
            {entry.name}
          </button>
        ) : (
          <span className="pick-name"><IconFile size={18} stroke={1.6} aria-hidden />{entry.name}</span>
        ),
    },
    { id: "size", title: t("browse.col_size"), cell: (entry: RemoteEntry) => (entry.size === null ? null : sizeText(entry.size, language)) },
    { id: "changed", title: t("browse.col_changed"), cell: (entry: RemoteEntry) => shortDate(entry.modified_at, language) },
    {
      id: "act",
      title: "",
      cell: (entry: RemoteEntry) =>
        entry.folder ? null : (
          <Button size="compact-sm" variant="default" aria-label={t("browse.download_name", { name: entry.name })} disabled={p.off || p.working} onClick={() => p.download(entry)}>
            {t("browse.download")}
          </Button>
        ),
    },
  ];
  return (
    <>
      <div className="browse-rows">
        <Rows items={items} columns={columns} empty={empty} label={t("browse.files_label")} />
      </div>
      {p.entries.next !== null && (
        <div className="browse-more">
          <Button variant="default" disabled={p.off || p.entries.busy} onClick={p.entries.more}>{t("browse.more")}</Button>
        </div>
      )}
    </>
  );
}

function Failed(p: { remote: Remote; failure: EntryFailure; off: boolean; retry(): void }): JSX.Element {
  const t = useText();
  const found = useWords()(p.failure.code, p.failure.values);
  const hostKey = hostKeyOf(p.failure);
  if (hostKey !== undefined) {
    return <HostKeyRefusal remote={p.remote} prompt={hostKey} off={p.off} retry={p.retry} />;
  }
  return (
    <Message tone="bad" icon={<Glyph name="warn" size={44} />} title={found.title} actions={<Button onClick={p.retry}>{t("list.retry")}</Button>}>
      {found.text}
    </Message>
  );
}

type BrowserProps = { remote: Remote; off: boolean; root: string; edit(): void };

function useFolderActions(p: BrowserProps, path: string) {
  const t = useText();
  const words = useWords();
  const add = useAdd();
  const [working, setWorking] = useState(false);
  const [notice, setNotice] = useState<Notice>();
  const [many, setMany] = useState<RemoteEntry[]>();
  const fail = (failure: EntryFailure): Notice => ({ bad: true, text: t("browse.failed", words(failure.code, failure.values)) });

  async function download(entry: RemoteEntry): Promise<void> {
    setWorking(true);
    setNotice(undefined);
    const done = await add(fileLink(p.remote, entry), crypto.randomUUID());
    setNotice(done.kind === "added" ? { bad: false, text: t("browse.added", { name: entry.name }) } : fail({ code: done.code, values: done.values ?? {} }));
    setWorking(false);
  }

  async function send(files: RemoteEntry[]): Promise<void> {
    setMany(undefined);
    setWorking(true);
    const done = await addLinks(folderLinks(p.remote, path, files, p.root));
    setNotice(done.kind === "added" ? { bad: false, text: t("browse.folder_added", { count: done.total }) } : fail(done));
    setWorking(false);
  }

  async function folder(): Promise<void> {
    setWorking(true);
    setNotice(undefined);
    const tree = await readTree(p.remote.id, path);
    if (tree.kind === "listed" && tree.files.length > 0 && tree.files.length <= MANY_FILES) return send(tree.files);
    if (tree.kind === "failed") setNotice(fail(tree));
    else if (tree.files.length === 0) setNotice({ bad: false, text: t("browse.folder_none") });
    else setMany(tree.files);
    setWorking(false);
    return undefined;
  }

  return { working, notice, many, download, folder, send, cancel: () => setMany(undefined) };
}

function Many(p: { count: number; yes(): void; no(): void }): JSX.Element {
  const t = useText();
  return (
    <Dialog
      title={t("browse.many_title")}
      onClose={p.no}
      footer={
        <>
          <Button variant="default" onClick={p.no}>{t("browse.cancel")}</Button>
          <Button data-autofocus onClick={p.yes}>{t("browse.many_yes", { count: p.count })}</Button>
        </>
      }
    >
      <p>{t("browse.many_text", { count: p.count })}</p>
    </Dialog>
  );
}

/** One remote: its folder as a file tree. The parent gives it a new key when another remote is chosen. */
function Browser(p: BrowserProps): JSX.Element {
  const t = useText();
  const [path, setPath] = useState(p.remote.path);
  const entries = useEntries(p.remote.id, path);
  const act = useFolderActions(p, path);
  let body: JSX.Element;
  if (entries.status === "loading") body = <Waiting />;
  else if (entries.status === "failed") body = <Failed remote={p.remote} failure={entries.failure} off={p.off} retry={entries.retry} />;
  else body = <Listing entries={entries} working={act.working} off={p.off} open={setPath} download={(entry) => void act.download(entry)} />;
  const many = act.many;
  return (
    <Panel
      flush
      title={remoteTitle(p.remote)}
      actions={
        <>
          <EditButton name={p.remote.name} onEdit={p.edit} />
          <Button variant="default" disabled={p.off || act.working || p.root === ""} onClick={() => void act.folder()}>{t("browse.download_folder")}</Button>
        </>
      }
    >
      <Crumbs path={path} open={setPath} />
      {act.notice && <p className={act.notice.bad ? "browse-notice browse-problem" : "browse-notice"} role={act.notice.bad ? "alert" : "status"}>{act.notice.text}</p>}
      {body}
      {many !== undefined && <Many count={many.length} yes={() => void act.send(many)} no={act.cancel} />}
    </Panel>
  );
}

function Connections(p: { remotes: Remote[]; selected: string; pick(id: string): void }): JSX.Element {
  const t = useText();
  return (
    <Panel title={t("browse.connections")}>
      <div className="browse-tabs">
        {p.remotes.map((remote) => (
          <Button key={remote.id} variant={remote.id === p.selected ? "light" : "subtle"} justify="flex-start" aria-pressed={remote.id === p.selected} onClick={() => p.pick(remote.id)}>
            {remote.name}
          </Button>
        ))}
      </div>
    </Panel>
  );
}

type RemotesProps = { board: ReturnType<typeof useRemoteBoard>; selected: Remote | undefined; off: boolean; root: string; again: number; pick(id: string): void; edit(remote: Remote): void };

function Remotes(p: RemotesProps): JSX.Element {
  const t = useText();
  if (p.board.status === "loading") return <Waiting />;
  if (p.board.status === "failed") return <Unreadable code="engine.unreachable" retry={p.board.reload} />;
  const selected = p.selected;
  if (selected === undefined) return <Message icon={<Glyph name="inbox" size={44} />} title={t("browse.empty_title")}>{t("browse.empty_text")}</Message>;
  return (
    <div className="browse-by">
      <Connections remotes={p.board.items} selected={selected.id} pick={p.pick} />
      <Browser key={`${selected.id}:${p.again}`} remote={selected} off={p.off} root={p.root} edit={() => p.edit(selected)} />
    </div>
  );
}

/** V38: browse a download source (FTP, SFTP, WebDAV, S3) as a file tree, and download from it. */
export function Browse(): JSX.Element {
  const t = useText();
  const connection = useConnection();
  const board = useRemoteBoard();
  const roots = useRoots();
  const [chosen, setChosen] = useState<string>();
  const [again, setAgain] = useState(0);
  const [editing, setEditing] = useState<Remote | "new">();
  const off = connection.state !== "open";
  const selected = board.items.find((remote) => remote.id === chosen) ?? board.items[0];
  const root = (roots.find((item) => item.default) ?? roots[0])?.id ?? "";
  const ready = board.status === "ready";

  return (
    <Page wide title={t("browse.title")} hint={t("browse.hint")} actions={ready && !off ? <Button onClick={() => setEditing("new")}>{t("browse.add")}</Button> : undefined}>
      {off && (
        <Message tone="bad" icon={<Glyph name="cloud_off" size={44} />} title={t("browse.offline_title")} actions={<Button onClick={connection.retry}>{t("list.reconnect")}</Button>}>
          {t("browse.offline_text")}
        </Message>
      )}
      <div hidden={off}>
        <Remotes board={board} selected={selected} off={off} root={root} pick={(id) => { setChosen(id); setAgain((n) => n + 1); }} again={again} edit={setEditing} />
      </div>
      {editing !== undefined && (
        <RemoteForm
          remote={editing === "new" ? undefined : editing}
          off={off}
          close={() => setEditing(undefined)}
          saved={() => { setEditing(undefined); board.reload(); }}
        />
      )}
    </Page>
  );
}
