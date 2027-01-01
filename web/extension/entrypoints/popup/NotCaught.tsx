import { useEffect, useState, type JSX } from "react";
import { askEngineOrigin } from "../../capture/relay.ts";
import { headersFor } from "../../capture/context.ts";
import { captureKey } from "../../capture/key.ts";
import {
  isCapturePolicy,
  isEngineOffError,
  onSite,
  readEngineOffMisses,
  siteOf,
  type CaptureMiss,
  type CapturePolicy,
} from "../../capture/policy.ts";
import { call } from "../../bridge/port.ts";
import { readCancels, readRefused, refuseSite, shouldOffer, type CancelArea } from "../../capture/cancels.ts";
import { copyForMiss, mergeMissed, skipSitesAfterAllowing, skipSitesAfterToggle, typesAfterMiss, type MissedAction } from "./missed.ts";
import "./popup.css";

type Language = "vi" | "en";
type Connection = "loading" | "ready" | "offline";
type TabSummary = { id?: number | undefined; url?: string | undefined; incognito?: boolean | undefined };

const POLL_MS = 5_000;
const REQUEST_TIMEOUT_MS = 5_000;

const WORDS: Record<Language, { title: string; heading: string; empty: string; offline: string; saveFailed: string; stale: string; offer: (site: string) => string; stop: string; keep: string }> = {
  vi: {
    title: "xDownloader",
    heading: "Không bắt trong 10 phút qua",
    empty: "Không có link nào bị bỏ qua trong 10 phút qua",
    offline: "Không thể kết nối tới app",
    saveFailed: "Không lưu được thay đổi",
    stale: "Cài đặt đã thay đổi. Hãy thử lại.",
    offer: (site) => `Bạn đã hủy tải hai lần trên ${site}. Không bắt link trên trang này nữa?`,
    stop: "Đừng bắt nữa",
    keep: "Giữ bắt",
  },
  en: {
    title: "xDownloader",
    heading: "Not captured in the last 10 minutes",
    empty: "No links were left uncaptured in the last 10 minutes",
    offline: "Could not connect to the app",
    saveFailed: "Could not save the change",
    stale: "Settings changed. Try again.",
    offer: (site) => `You cancelled twice on ${site}. Stop capturing links on this site?`,
    stop: "Stop capturing",
    keep: "Keep capturing",
  },
};

function language(): Language {
  const locale = globalThis.chrome?.i18n?.getUILanguage?.() ?? globalThis.navigator?.language ?? "en";
  return locale.toLowerCase().startsWith("vi") ? "vi" : "en";
}

function useColorScheme(): void {
  useEffect(() => {
    const root = document.documentElement;
    const oldValue = root.getAttribute("data-mantine-color-scheme");
    const query = window.matchMedia("(prefers-color-scheme: dark)");
    const setScheme = (): void => root.setAttribute("data-mantine-color-scheme", query.matches ? "dark" : "light");
    setScheme();
    query.addEventListener("change", setScheme);
    return () => {
      query.removeEventListener("change", setScheme);
      if (oldValue === null) root.removeAttribute("data-mantine-color-scheme");
      else root.setAttribute("data-mantine-color-scheme", oldValue);
    };
  }, []);
}

function within<T>(promise: Promise<T>): Promise<T> {
  let timer: number | undefined;
  const timeout = new Promise<never>((_resolve, reject) => {
    timer = window.setTimeout(() => reject(new Error("engine.timeout")), REQUEST_TIMEOUT_MS);
  });
  return Promise.race([promise, timeout]).finally(() => window.clearTimeout(timer));
}

function activeTab(): Promise<TabSummary | undefined> {
  return globalThis.chrome.tabs.query({ active: true, currentWindow: true }).then((tabs) => tabs[0]).catch(() => undefined);
}

async function readPolicy(): Promise<CapturePolicy | null> {
  try {
    const value = await within(call<unknown>("GET", "/capture-policy"));
    return isCapturePolicy(value) ? value : null;
  } catch {
    return null;
  }
}

async function readMisses(): Promise<CaptureMiss[] | null> {
  try {
    const value = await within(call<unknown>("GET", "/captures/missed?minutes=10"));
    return Array.isArray(value) ? value as CaptureMiss[] : null;
  } catch {
    return null;
  }
}

function shownMisses(engineOff: CaptureMiss[], incoming: CaptureMiss[] | null, current: CaptureMiss[]): CaptureMiss[] {
  const engineRows = incoming ?? current.filter((row) => row.reason !== "engine_off");
  return mergeMissed(engineOff, engineRows);
}

function localArea(): CancelArea | undefined {
  const area = globalThis.chrome?.storage?.local;
  return area === undefined ? undefined : { get: (keys) => area.get(keys), set: (items) => area.set(items) };
}

async function readOffer(site: string, policy: CapturePolicy | null): Promise<boolean> {
  if (site === "" || policy === null || policy.skip_sites.some((entry) => onSite(site, entry))) return false;
  const area = localArea();
  const [cancels, refused] = await Promise.all([readCancels(area), readRefused(area)]);
  return shouldOffer(cancels, site, refused, Date.now());
}

function webSite(raw: string): string {
  try {
    const url = new URL(raw);
    return url.protocol === "http:" || url.protocol === "https:" ? siteOf(url.hostname) : "";
  } catch {
    return "";
  }
}

function sameMiss(left: CaptureMiss, right: CaptureMiss): boolean {
  return left.at === right.at && left.link === right.link && left.reason === right.reason;
}

function AppMark(): JSX.Element {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M6 2.75h8l4.25 4.5v14H6z" />
      <path d="M14 2.75v4.5h4.25M9 12h6M9 16h6" />
    </svg>
  );
}

function CaptureSwitch(p: { checked: boolean; disabled: boolean; onToggle(): void; language: Language }): JSX.Element {
  return (
    <button
      aria-checked={p.checked}
      aria-label={p.language === "vi" ? "Bắt link trên trang này" : "Capture links on this site"}
      className="capture-switch"
      disabled={p.disabled}
      onClick={p.onToggle}
      role="switch"
      type="button"
    >
      <span className="switch-label">{p.language === "vi" ? "Bắt link trên trang này" : "Capture links on this site"}</span>
      <span aria-hidden="true" className="switch-track"><span className="switch-thumb" /></span>
    </button>
  );
}

function needsEngine(action: MissedAction | null): boolean {
  return action === "unskip" || action === "settings" || action === "type" || action === "force";
}

function actionDisabled(
  action: MissedAction | null,
  pending: boolean,
  engineDisabled: boolean,
  policy: CapturePolicy | null,
  canType: boolean,
): boolean {
  const engineNeeded = needsEngine(action);
  return pending || (engineNeeded && engineDisabled) || (engineNeeded && policy === null) || (action === "type" && !canType);
}

function hasAction(action: MissedAction | null, canType: boolean): boolean {
  return action !== null && (action !== "type" || canType);
}

function MissedRow(p: {
  miss: CaptureMiss;
  policy: CapturePolicy | null;
  language: Language;
  engineDisabled: boolean;
  pending: boolean;
  onAction(action: MissedAction, miss: CaptureMiss): void;
}): JSX.Element {
  const copy = copyForMiss(p.miss, p.policy, p.language);
  const name = p.miss.name === "" ? p.miss.link : p.miss.name;
  const canType = p.policy !== null && typesAfterMiss(p.policy, p.miss) !== null;
  const disabled = actionDisabled(copy.action, p.pending, p.engineDisabled, p.policy, canType);
  return (
    <li className="missed-row">
      <span aria-hidden="true" className="file-icon"><AppMark /></span>
      <div className="missed-copy">
        <span className="missed-name" title={name}>{name}</span>
        <span className="missed-reason">{copy.reason}</span>
      </div>
      {!hasAction(copy.action, canType) ? null : (
        <button
          className={copy.action === "app" ? "missed-action missed-action-app" : "missed-action"}
          disabled={disabled}
          onClick={() => p.onAction(copy.action as MissedAction, p.miss)}
          type="button"
        >
          {copy.actionLabel}
        </button>
      )}
    </li>
  );
}

/** V69: explain recent missed captures and update the existing capture policy on explicit actions. */
export function NotCaught(): JSX.Element {
  const lang = language();
  const text = WORDS[lang];
  const [site, setSite] = useState("");
  const [incognito, setIncognito] = useState(false);
  const [policy, setPolicy] = useState<CapturePolicy | null>(null);
  const [rows, setRows] = useState<CaptureMiss[]>([]);
  const [connection, setConnection] = useState<Connection>("loading");
  const [pending, setPending] = useState(false);
  const [actionError, setActionError] = useState("");
  const [offer, setOffer] = useState(false);
  useColorScheme();

  useEffect(() => {
    let mounted = true;
    let timer: number | undefined;

    async function refresh(): Promise<void> {
      const [tab, engineOff, nextPolicy, nextRows] = await Promise.all([
        activeTab(),
        readEngineOffMisses(globalThis.chrome?.storage?.session),
        readPolicy(),
        readMisses(),
      ]);
      if (!mounted) return;
      const nextSite = webSite(tab?.url ?? "");
      const offered = await readOffer(nextSite, nextPolicy);
      if (!mounted) return;
      setSite(nextSite);
      setOffer(offered);
      setIncognito(tab?.incognito === true);
      if (nextPolicy !== null) setPolicy(nextPolicy);
      setRows((current) => shownMisses(engineOff, nextRows, current));
      setConnection(nextPolicy === null || nextRows === null ? "offline" : "ready");
      setActionError("");
      timer = window.setTimeout(() => void refresh(), POLL_MS);
    }

    void refresh();
    return () => {
      mounted = false;
      window.clearTimeout(timer);
    };
  }, []);

  async function patchPolicy(currentPolicy: CapturePolicy, fields: Partial<CapturePolicy>): Promise<boolean> {
    try {
      const updated = await within(call<unknown>("PATCH", "/capture-policy", fields, [["If-Match", `"${String(currentPolicy.revision)}"`]]));
      if (!isCapturePolicy(updated)) throw new Error("capture.policy.invalid");
      setPolicy(updated);
      setActionError("");
      return true;
    } catch (error) {
      if (isEngineOffError(error)) setConnection("offline");
      setActionError(error instanceof Error && error.message === "revision.old" ? text.stale : text.saveFailed);
      return false;
    }
  }

  async function openEngine(path: string): Promise<void> {
    try {
      await within(call("GET", "/health"));
      const origin = await askEngineOrigin((message) => globalThis.chrome.runtime.sendMessage(message));
      if (origin === undefined) throw new Error("engine.origin.unknown");
      await globalThis.chrome.tabs.create({ url: new URL(path, origin).href });
    } catch {
      setConnection("offline");
      setActionError(text.offline);
    }
  }

  async function forceCapture(miss: CaptureMiss): Promise<void> {
    const headers = await headersFor({ url: miss.link, finalUrl: miss.link, referrer: miss.page, incognito });
    const key = await captureKey("GET", miss.link, null);
    await within(call("POST", "/captures", {
      link: miss.link,
      method: "GET",
      page: miss.page,
      headers,
      size: null,
      name: miss.name === "" ? null : miss.name,
      private: incognito,
      force: true,
    }, [["Idempotency-Key", key]]));
    setRows((current) => current.filter((row) => !sameMiss(row, miss)));
  }

  async function actOn(action: MissedAction, miss: CaptureMiss): Promise<void> {
    setPending(true);
    setActionError("");
    try {
      await performAction(action, miss);
    } catch (error) {
      if (isEngineOffError(error)) setConnection("offline");
      setActionError(text.saveFailed);
    } finally {
      setPending(false);
    }
  }

  async function performAction(action: MissedAction, miss: CaptureMiss): Promise<void> {
    switch (action) {
      case "verify": await globalThis.chrome.tabs.create({ url: miss.page || miss.link }); break;
      case "options": await globalThis.chrome.runtime.openOptionsPage(); break;
      case "app": await openEngine("/"); break;
      case "settings": await openEngine("/settings/capture"); break;
      case "unskip": await patchPolicy(policy!, { skip_sites: skipSitesAfterAllowing(policy!, miss.site) }); break;
      case "type": await patchPolicy(policy!, { types: typesAfterMiss(policy!, miss)! }); break;
      case "force": await forceCapture(miss); break;
    }
  }

  async function toggleSite(currentPolicy: CapturePolicy, currentSite: string): Promise<void> {
    setPending(true);
    setActionError("");
    await patchPolicy(currentPolicy, { skip_sites: skipSitesAfterToggle(currentPolicy, currentSite) });
    setPending(false);
  }

  async function stopSite(currentPolicy: CapturePolicy, currentSite: string): Promise<void> {
    setPending(true);
    setActionError("");
    if (await patchPolicy(currentPolicy, { skip_sites: skipSitesAfterToggle(currentPolicy, currentSite) })) setOffer(false);
    setPending(false);
  }

  async function keepSite(currentSite: string): Promise<void> {
    setOffer(false);
    await refuseSite(localArea(), currentSite);
  }

  const capturingSite = policy !== null && site !== "" && !policy.skip_sites.some((entry) => onSite(site, entry));
  const engineLocked = connection !== "ready" || pending;
  const alert = connection === "offline" ? text.offline : actionError;

  return (
    <main className="not-caught" lang={lang}>
      <header className="popup-header">
        <h1>{text.title}</h1>
        <CaptureSwitch checked={capturingSite} disabled={engineLocked || site === ""} onToggle={() => void toggleSite(policy!, site)} language={lang} />
      </header>
      {alert === "" ? null : <p className="popup-alert" role="alert">{alert}</p>}
      {!offer || policy === null ? null : (
        <section aria-label={text.offer(site)} className="skip-offer">
          <p>{text.offer(site)}</p>
          <div className="skip-offer-actions">
            <button className="missed-action missed-action-app" disabled={engineLocked} onClick={() => void stopSite(policy, site)} type="button">{text.stop}</button>
            <button className="missed-action" onClick={() => void keepSite(site)} type="button">{text.keep}</button>
          </div>
        </section>
      )}
      <section aria-labelledby="missed-title" className="missed-section">
        <h2 id="missed-title">{text.heading}</h2>
        {rows.length === 0 ? <p className="missed-empty">{text.empty}</p> : (
          <ul aria-label={text.heading} className="missed-list">
            {rows.map((miss) => (
              <MissedRow
                key={`${miss.at}/${miss.link}/${miss.reason}`}
                miss={miss}
                policy={policy}
                language={lang}
                engineDisabled={connection !== "ready"}
                pending={pending}
                onAction={(action, row) => void actOn(action, row)}
              />
            ))}
          </ul>
        )}
      </section>
    </main>
  );
}
