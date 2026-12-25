import { NavLink } from "react-router";
import { useText, type Key } from "@xdownloader/design/i18n";
import { Log } from "./Log.tsx";

export const TABS = ["overview", "connections", "log", "preview", "torrent"] as const;
export type Tab = (typeof TABS)[number];

const LABELS: Record<Tab, Key> = {
  overview: "detail.tab.overview",
  connections: "detail.tab.connections",
  log: "log.tab",
  preview: "detail.tab.preview",
  torrent: "detail.tab.torrent",
};

export function isTab(value: string | undefined): value is Tab {
  return TABS.some((tab) => tab === value);
}

// A tab without a view yet shows nothing: the panel stays empty.
export function Detail(p: { id: string; tab: string }) {
  const t = useText();
  return (
    <main>
      <h1>{t("app.title")}</h1>
      <nav aria-label={p.id}>
        {TABS.map((tab) => (
          <NavLink key={tab} to={`/downloads/${p.id}/${tab}`}>
            {t(LABELS[tab])}
          </NavLink>
        ))}
      </nav>
      <section role="tabpanel" data-tab={p.tab}>
        {p.tab === "log" && <Log key={p.id} id={p.id} />}
      </section>
    </main>
  );
}
