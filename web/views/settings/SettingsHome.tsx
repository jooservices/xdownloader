import { Select, TextInput } from "@mantine/core";
import { IconSearch } from "@tabler/icons-react";
import { useConnection } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Page, Panel } from "@xdownloader/design/kit";
import { useEffect, useState, type JSX } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router";
import { pages } from "./pages.tsx";
import { pageOf, search, type Hit } from "./search-model.ts";
import type { SettingsPage } from "./types.ts";
import "./SettingsHome.css";

export type { SettingsPage, SettingsRow } from "./types.ts";

const ROOT = "/settings";
const addressOf = (page: string, row?: string): string => (row === undefined ? `${ROOT}/${page}` : `${ROOT}/${page}?row=${row}`);

function Results(p: { hits: Hit[]; off: boolean; open(hit: Hit): void }): JSX.Element {
  const t = useText();
  return (
    <Panel title={t("settings.results", { count: p.hits.length })}>
      {p.hits.length === 0 ? (
        <p className="set-none">{t("settings.none")}</p>
      ) : (
        <div className="stack">
          {p.hits.map((hit) => (
            <button key={`${hit.page.id}/${hit.row?.id}`} type="button" className="hit" disabled={p.off} onClick={() => p.open(hit)}>
              <span className="strong">{t(hit.row?.label ?? hit.page.title)}</span>
              <span className="sub">{hit.row === null ? t("settings.page_hit") : t(hit.page.title)}</span>
            </button>
          ))}
        </div>
      )}
    </Panel>
  );
}

/** Moves the focus to the row that a search result named, once its page is shown. */
function useFocusRow(row: string | null, page: string): void {
  useEffect(() => {
    if (row !== null) {
      document.getElementById(`row-${row}`)?.focus();
    }
  }, [row, page]);
}

function Body(p: { page: SettingsPage }): JSX.Element {
  const t = useText();
  return (
    <>
      <h2 className="set-title">{t(p.page.title)}</h2>
      {p.page.id === "capture" && <p className="set-hint">{t("settings.capture.hint")}</p>}
      {p.page.groups.map((group) => (
        <Panel key={group.title} title={t(group.title)}>
          <div className="settings">
            {group.rows.map((row) => (
              <div className="setting" key={row.id} id={`row-${row.id}`} tabIndex={-1}>
                <div>
                  <span className="setting-name">{t(row.label)}</span>
                  {row.hint && <span className="setting-hint">{t(row.hint)}</span>}
                </div>
                <div className="setting-control">{row.control}</div>
              </div>
            ))}
          </div>
        </Panel>
      ))}
    </>
  );
}

function Groups(p: { here: string; off: boolean; shown: boolean; go(page: string): void }): JSX.Element {
  const t = useText();
  const name = t("settings.groups");
  return (
    <>
      <Select className="set-pick" aria-label={name} data={pages.map((page) => ({ value: page.id, label: t(page.title) }))} value={p.here} disabled={p.off} allowDeselect={false} onChange={(id) => p.go(id as string)} />
      <nav aria-label={name}>
        {pages.map((page) => (
          <button key={page.id} type="button" className="set-link" disabled={p.off} aria-current={p.shown && page.id === p.here ? "page" : undefined} onClick={() => p.go(page.id)}>
            {t(page.title)}
          </button>
        ))}
      </nav>
    </>
  );
}

/** The settings: a search over every page, the list of pages, and the page that is open. */
export function SettingsHome(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const [query, setQuery] = useState(params.get("q") ?? "");
  const page = pageOf(pages, useParams().page);
  const off = useConnection().state !== "open";
  const hits = query.trim() === "" ? null : search(pages, query, t);
  useFocusRow(params.get("row"), page.id);
  const go = (id: string, row?: string) => {
    setQuery("");
    void navigate(addressOf(id, row));
  };
  return (
    <Page wide title={t("settings.title")} hint={t("settings.hint")}>
      <div className="side-by">
        <div className="stack set-nav">
          <TextInput aria-label={t("settings.search")} placeholder={t("settings.search")} leftSection={<IconSearch size={17} />} value={query} onChange={(e) => setQuery(e.currentTarget.value)} />
          <Groups here={page.id} off={off} shown={hits === null} go={go} />
        </div>
        <div className={`stack${page.id === "capture" ? " capture-settings" : ""}`}>{hits === null ? <Body page={page} /> : <Results hits={hits} off={off} open={(hit) => go(hit.page.id, hit.row?.id)} />}</div>
      </div>
    </Page>
  );
}
