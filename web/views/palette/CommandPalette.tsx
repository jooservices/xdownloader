import { Modal } from "@mantine/core";
import { useRef, useState, type JSX, type KeyboardEvent } from "react";
import { useLocation, useNavigate } from "react-router";
import { Icon } from "@xdownloader/blocks/Icon.tsx";
import { pauseAll, useConnection, useDownloadList, usePreferences, useSummary } from "@xdownloader/data";
import { useText, type Key } from "@xdownloader/design/i18n";
import { Lost } from "../add/AddOne.tsx";
import { removeAddress } from "../add/confirm-model.ts";
import { useListSelection, type SelectionTarget } from "../downloads/useSelection.ts";
import { pages as settingsPages } from "../settings/pages.tsx";
import { FILES, commandsFor, moved, placesFor, rowsFor, settingsFor, type CommandId, type Place, type Row } from "./palette-model.ts";
import "./CommandPalette.css";

const LIST = "/downloads";
const ADD = `${LIST}/add`;
const MANY = `${LIST}/add/many`;

const KIND: Record<Row["kind"], Key> = {
  command: "palette.kind.command",
  page: "palette.kind.page",
  setting: "palette.kind.setting",
  file: "palette.kind.file",
};

function useRows(query: string, places: readonly Place[], busy: boolean, selected: boolean): { rows: Row[]; failed: boolean } {
  const t = useText();
  const found = useDownloadList({ q: query.trim(), filter: "", sort: "-added", limit: FILES });
  const count = Math.min(found.total, FILES);
  const files = Array.from({ length: count }, (_, at) => found.at(at)).flatMap((item) => (item === undefined ? [] : [{ id: item.id, name: item.name, site: item.site }]));
  const commands = commandsFor(query, t, busy, selected);
  const rest = FILES - commands.length;
  const parts = { commands, places: placesFor(query, places), settings: settingsFor(query, settingsPages, t), files: query.trim() === "" ? files.slice(0, Math.max(0, rest)) : files };
  return { rows: rowsFor(parts, t), failed: found.status === "failed" };
}

function useActions(close: () => void, selection: SelectionTarget | undefined) {
  const navigate = useNavigate();
  const { preferences, change } = usePreferences();
  const [fault, setFault] = useState<string>();
  const go = (to: string) => void navigate(to, { replace: true });
  const runCommand = async (id: CommandId) => {
    if (id === "add" || id === "many") {
      go(id === "add" ? ADD : MANY);
      return;
    }
    if (id === "remove") {
      if (selection !== undefined) {
        go(removeAddress(selection.scope, selection.count));
      }
      return;
    }
    const saved = id === "pause" ? await pauseAll() : await change({ mode: preferences?.mode === "full" ? "simple" : "full" });
    if (saved.kind === "failed") {
      setFault(saved.code);
      return;
    }
    close();
  };
  const run = (row: Row) => {
    if (row.kind === "command") {
      void runCommand(row.id);
    } else {
      go(row.kind === "file" ? `${LIST}/${row.id}/overview` : row.to);
    }
  };
  return { run, fault };
}

function Result(p: { row: Row; off: boolean; onRun(row: Row): void }): JSX.Element {
  const t = useText();
  const { row } = p;
  const hint = row.kind === "command" || row.kind === "page" ? t(KIND[row.kind]) : row.hint;
  return (
    <li>
      <button type="button" className="palette-row" data-kind={row.kind} disabled={p.off && row.kind === "command"} onClick={() => p.onRun(row)}>
        <span className="palette-title">{row.title}</span>
        <span className="palette-hint">{hint}</span>
      </button>
    </li>
  );
}

/** V02: Ctrl+K finds files, commands, pages and settings by keyboard. /downloads/palette */
export function CommandPalette(p: { places?: readonly Place[]; selection?: SelectionTarget }): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const fresh = useLocation().key === "default";
  const off = useConnection().state !== "open";
  const summary = useSummary();
  const storedSelection = useListSelection();
  const selection = p.selection ?? storedSelection;
  const [query, setQuery] = useState("");
  const list = useRef<HTMLUListElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const busy = summary !== undefined && summary.counts.running + summary.counts.queued > 0;
  const close = () => void (fresh ? navigate(LIST) : navigate(-1));
  const { rows, failed } = useRows(query, p.places ?? [], busy, selection !== undefined);
  const { run, fault } = useActions(close, selection);
  const buttons = () => Array.from(list.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? []);
  const focusAt = (next: number) => (next < 0 ? input.current : buttons()[next])?.focus();
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const current = buttons().indexOf(document.activeElement as HTMLButtonElement);
      focusAt(moved(current, event.key === "ArrowDown" ? 1 : -1, buttons().length));
    }
  };
  const first = rows.find((row) => !(off && row.kind === "command"));
  return (
    <Modal
      opened
      onClose={close}
      title={<span className="sr">{t("palette.title")}</span>}
      withCloseButton={false}
      padding={0}
      size={720}
      yOffset="8vh"
      transitionProps={{ duration: 0 }}
      classNames={{ content: "palette", header: "palette-header", body: "palette-body" }}
    >
      <div onKeyDown={onKey}>
        <label className="palette-search">
          <Icon name="search" size={22} />
          <input
            ref={input}
            data-autofocus
            type="text"
            role="searchbox"
            autoComplete="off"
            spellCheck={false}
            value={query}
            placeholder={t("palette.placeholder")}
            aria-label={t("palette.placeholder")}
            onChange={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && first !== undefined) {
                run(first);
              }
            }}
          />
        </label>
        {off && <Lost />}
        {failed && !off && <p role="status" className="palette-empty">{t("list.offline_title")}</p>}
        {fault !== undefined && <p role="status" className="palette-empty">{t("frame.pause_failed", { code: fault })}</p>}
        <ul className="palette-list" ref={list} aria-label={t("palette.results")}>
          {rows.map((row) => (
            <Result key={`${row.kind}:${row.id}`} row={row} off={off} onRun={run} />
          ))}
        </ul>
        {rows.length === 0 && query.trim() !== "" && <p className="palette-empty">{t("palette.none")}</p>}
      </div>
    </Modal>
  );
}
