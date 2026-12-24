import { Icon } from "@xdownloader/blocks/Icon.tsx";
import { OfflineBanner } from "@xdownloader/blocks/OfflineBanner.tsx";
import { SideList, type Mode, type Place } from "@xdownloader/blocks/SideList.tsx";
import { SpeedMeter } from "@xdownloader/blocks/SpeedMeter.tsx";
import { pauseAll, useCapabilities, useConnection, usePreferences, useSavedFilters, useSpeedLimit, useSummary } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { useEffect, useState, type JSX } from "react";
import { Outlet, useLocation, useNavigate } from "react-router";
import { addressOf, placeOf, visiblePages } from "./frame-model.ts";
import { pages } from "./pages.ts";
import "./AppFrame.css";

const ADD = "/downloads/add";
const LIST = "/downloads";

function Brand(): JSX.Element {
  const t = useText();
  return (
    <span className="frame-brand">
      <svg width="26" height="26" viewBox="0 0 26 26" aria-hidden="true">
        <rect x="2" y="3" width="22" height="5" rx="1" className="route-1" />
        <rect x="2" y="10.5" width="15" height="5" rx="1" className="route-2" />
        <rect x="2" y="18" width="8" height="5" rx="1" className="route-3" />
      </svg>
      <span>{t("app.title")}</span>
    </span>
  );
}

function Engine(p: { on: boolean }): JSX.Element {
  const t = useText();
  return (
    <span className="frame-engine">
      <Icon name="server" size={17} />
      <span>{t("frame.engine")}</span>
      <i className={p.on ? "frame-dot frame-dot-on" : "frame-dot frame-dot-off"} aria-hidden="true" />
      <span className="sr">{t(p.on ? "frame.engine_on" : "frame.engine_off")}</span>
    </span>
  );
}

/** Closes the menu of a narrow screen with Escape. */
function useEscape(on: boolean, close: () => void): void {
  useEffect(() => {
    if (!on) {
      return undefined;
    }
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && close();
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [on, close]);
}

function Bar(p: { lost: boolean; busy: boolean }): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const [failure, setFailure] = useState<string>();
  const stop = async () => {
    const saved = await pauseAll();
    setFailure(saved.kind === "failed" ? saved.code : undefined);
  };
  return (
    <div className="frame-bar">
      <button type="button" className="frame-primary" disabled={p.lost} onClick={() => navigate(ADD)}>
        <Icon name="plus" />
        {t("frame.add")}
      </button>
      <button type="button" className="frame-secondary" disabled={p.lost || !p.busy} onClick={() => void stop()}>
        <Icon name="pause" />
        {t("frame.pause_all")}
      </button>
      {failure !== undefined && <span role="status">{t("frame.pause_failed", { code: failure })}</span>}
    </div>
  );
}

function Tabs(p: { lost: boolean; path: string }): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const tabs = [
    { to: LIST, icon: "download", name: t("frame.tab_downloads") },
    { to: ADD, icon: "plus", name: t("frame.tab_add") },
  ] as const;
  return (
    <nav className="frame-tabs" aria-label={t("frame.quick")}>
      {tabs.map((tab) => (
        <button key={tab.to} type="button" disabled={p.lost} aria-current={p.path === tab.to ? "page" : undefined} onClick={() => navigate(tab.to)}>
          <Icon name={tab.icon} size={22} />
          <span>{tab.name}</span>
        </button>
      ))}
    </nav>
  );
}

/** The frame of the web app: top bar with the speed, the side list, the bar with the two buttons, and the view. */
export function AppFrame(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const here = useLocation();
  const { state, retry } = useConnection();
  const summary = useSummary();
  const capabilities = useCapabilities();
  const saved = useSavedFilters();
  const { preferences, change } = usePreferences();
  const speed = useSpeedLimit();
  const [menu, setMenu] = useState(false);
  const lost = state !== "open";
  const mode: Mode = preferences?.mode ?? "simple";
  const close = () => setMenu(false);
  useEscape(menu, close);
  const go = (place: Place) => {
    close();
    navigate(addressOf(place, pages));
  };
  return (
    <div className="frame" data-menu={menu}>
      <header className="frame-top">
        <button type="button" className="frame-burger" aria-label={t("frame.menu_open")} aria-expanded={menu} aria-controls="frame-side" disabled={lost} onClick={() => setMenu(!menu)}>
          <Icon name="menu" size={22} />
        </button>
        <Brand />
        <Engine on={!lost} />
        <span className="frame-grow" />
        {summary !== undefined && (
          <SpeedMeter speed={summary.bytes_per_sec} unit={preferences?.speed_unit ?? "MB/s"} limit={speed.limit} presets={speed.presets} disabled={lost || !speed.ready} onLimit={(limit) => void speed.set(limit)} />
        )}
      </header>
      <aside className="frame-side" id="frame-side">
        <button type="button" className="frame-close" aria-label={t("frame.menu_close")} disabled={lost} onClick={close}>
          <Icon name="close" size={20} />
        </button>
        <SideList
          counts={summary?.counts}
          filters={saved.filter((f) => f.pinned)}
          pages={visiblePages(pages, capabilities, mode).map((p) => ({ id: p.id, label: t(p.title) }))}
          active={placeOf(here.pathname, here.search, pages)}
          mode={mode}
          disabled={lost}
          onGo={go}
          onMode={(next) => void change({ mode: next })}
        />
      </aside>
      <main className="frame-main">
        {state !== "open" && <OfflineBanner state={state} onRetry={retry} />}
        <Bar lost={lost} busy={summary !== undefined && summary.counts.running + summary.counts.queued > 0} />
        <div className="frame-content">
          <Outlet />
        </div>
      </main>
      <Tabs lost={lost} path={here.pathname} />
    </div>
  );
}
