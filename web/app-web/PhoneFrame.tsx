import { Icon } from "@xdownloader/blocks/Icon.tsx";
import { useConnection } from "@xdownloader/data";
import { useText, type Key } from "@xdownloader/design/i18n";
import { useState, type JSX } from "react";
import { useLocation, useNavigate } from "react-router";
import { TABS, tabOf, type TabId } from "./frame-model.ts";
import { useInstall } from "./pwa.ts";

const NAMES: Record<TabId, Key> = {
  downloads: "frame.tab_downloads",
  schedule: "frame.tab_schedule",
  add: "frame.tab_add",
  devices: "frame.tab_devices",
  settings: "frame.tab_settings",
};

const DRAWN: Record<Exclude<TabId, "downloads" | "add">, string> = {
  schedule: "M7 3v3M17 3v3M5 6h14a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1zM4 10h16M12 13v3l2 1",
  devices: "M4 5h16a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM8 20h8M12 16v4",
  settings: "M12 9a3 3 0 1 0 0 6a3 3 0 0 0 0-6zM12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6l1.4 1.4M17 17l1.4 1.4M5.6 18.4L7 17M17 7l1.4-1.4",
};

function Mark(p: { id: TabId }): JSX.Element {
  if (p.id === "downloads" || p.id === "add") {
    return <Icon name={p.id === "add" ? "plus" : "download"} size={22} />;
  }
  return (
    <svg width="22" height="22" viewBox="0 0 24 24" fill="none" className="icon" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={DRAWN[p.id]} />
    </svg>
  );
}

function Install(): JSX.Element | null {
  const t = useText();
  const { kind, install } = useInstall();
  const [guide, setGuide] = useState(false);
  if (kind === "none") {
    return null;
  }
  return (
    <div className="phone-install">
      <button type="button" onClick={() => (kind === "prompt" ? void install() : setGuide(!guide))}>
        {t("frame.install")}
      </button>
      {kind === "guide" && guide && <p role="status">{t("frame.install_guide")}</p>}
    </div>
  );
}

/** The bar at the bottom of a phone: Tải, Lịch, Thêm, Máy, Cài đặt, and the way to install the app. */
export function PhoneFrame(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const here = useLocation();
  const { state } = useConnection();
  const open = tabOf(here.pathname);
  return (
    <div className="phone">
      <Install />
      <nav className="frame-tabs" aria-label={t("frame.quick")}>
        {TABS.map((tab) => (
          <button key={tab.id} type="button" className={tab.id === "add" ? "frame-tab-add" : undefined} disabled={state !== "open"} aria-current={open === tab.id ? "page" : undefined} onClick={() => navigate(tab.to)}>
            <Mark id={tab.id} />
            <span>{t(NAMES[tab.id])}</span>
          </button>
        ))}
      </nav>
    </div>
  );
}
