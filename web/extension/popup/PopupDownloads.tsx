import { useEffect, useState, type JSX } from "react";
import { call } from "../bridge/port.ts";
import { isEngineOffError } from "../capture/policy.ts";
import { DOWNLOADS_QUERY, asDownloads, asSpeed, modeOf, percentOf, speedText, type Mode, type PopupDownload } from "./downloads-model.ts";
import { POLL_MS, language, openEnginePath, useColorScheme, within, type Connection, type Language } from "./shared.tsx";
import "../entrypoints/popup/popup.css";
import "./popup-media.css";
import "./popup-downloads.css";

interface Copy {
  title: string;
  speed: string;
  heading: (count: number) => string;
  emptyHeading: string;
  empty: string;
  pausedHeading: string;
  pause: string;
  resume: string;
  pauseAll: string;
  resumeAll: string;
  openApp: string;
  offline: string;
  failed: string;
  loading: string;
  percentUnknown: string;
}

const WORDS: Record<Language, Copy> = {
  vi: {
    title: "xDownloader",
    speed: "Tốc độ",
    heading: (n) => `${n} file đang tải`,
    emptyHeading: "Đang tải",
    empty: "Không có file nào đang tải",
    pausedHeading: "Đã tạm dừng",
    pause: "Tạm dừng",
    resume: "Tiếp tục",
    pauseAll: "Tạm dừng tất cả",
    resumeAll: "Tiếp tục tất cả",
    openApp: "Mở app",
    offline: "Không thể kết nối tới app",
    failed: "Không đổi được trạng thái",
    loading: "Đang đọc danh sách",
    percentUnknown: "chưa rõ dung lượng",
  },
  en: {
    title: "xDownloader",
    speed: "Speed",
    heading: (n) => `${n} ${n === 1 ? "file" : "files"} downloading`,
    emptyHeading: "Downloading",
    empty: "No file is downloading",
    pausedHeading: "Paused",
    pause: "Pause",
    resume: "Resume",
    pauseAll: "Pause all",
    resumeAll: "Resume all",
    openApp: "Open app",
    offline: "Could not connect to the app",
    failed: "Could not change the state",
    loading: "Reading the list",
    percentUnknown: "size unknown",
  },
};

type Read = { speed: number | null; items: PopupDownload[] };

async function read(): Promise<Read> {
  const [summary, page] = await Promise.all([within(call<unknown>("GET", "/summary")), within(call<unknown>("GET", DOWNLOADS_QUERY))]);
  return { speed: asSpeed(summary), items: asDownloads(page) };
}

/** The list and the speed, read now and again every five seconds; "offline" when a read fails. */
function usePolling() {
  const [connection, setConnection] = useState<Connection>("loading");
  const [data, setData] = useState<Read>({ speed: null, items: [] });
  useEffect(() => {
    let mounted = true;
    let timer: number | undefined;
    async function refresh(): Promise<void> {
      try {
        const next = await read();
        if (!mounted) return;
        setData(next);
        setConnection("ready");
      } catch {
        if (!mounted) return;
        setConnection("offline");
      }
      timer = window.setTimeout(() => void refresh(), POLL_MS);
    }
    void refresh();
    return () => {
      mounted = false;
      window.clearTimeout(timer);
    };
  }, []);
  return { connection, setConnection, data, setData };
}

function Row(p: { item: PopupDownload; text: Copy; disabled: boolean; onChange(item: PopupDownload): void }): JSX.Element {
  const percent = percentOf(p.item);
  const paused = p.item.desired === "paused";
  return (
    <li className="media-row down-row">
      <div className="media-copy">
        <span className="media-name" title={p.item.name}>{p.item.name}</span>
        <div className="down-bar" role="progressbar" aria-label={p.item.name} {...(percent === null ? {} : { "aria-valuenow": percent, "aria-valuemin": 0, "aria-valuemax": 100 })}>
          <i style={{ width: `${percent ?? 0}%` }} />
        </div>
        <span className="media-meta num">{percent === null ? p.text.percentUnknown : `${percent}%`}</span>
      </div>
      <button
        aria-label={`${paused ? p.text.resume : p.text.pause} ${p.item.name}`}
        className="media-action"
        disabled={p.disabled}
        onClick={() => p.onChange(p.item)}
        type="button"
      >
        {paused ? p.text.resume : p.text.pause}
      </button>
    </li>
  );
}

function headingOf(mode: Mode, items: readonly PopupDownload[], text: Copy): string {
  if (mode === "running") return text.heading(items.filter((item) => item.desired === "running").length);
  return mode === "paused" ? text.pausedHeading : text.emptyHeading;
}

/** The one button for every file: resume them when all are paused, else pause what runs. */
function allOf(mode: Mode, text: Copy): { label: string; run(): Promise<unknown> } {
  return mode === "paused"
    ? { label: text.resumeAll, run: () => call("POST", "/operations", { action: "resume", filter: "state:paused" }) }
    : { label: text.pauseAll, run: () => call("POST", "/operations", { action: "pause", filter: "state:running" }) };
}

/** V65 (and V04, the menu of the icon): what is downloading, its total speed, and pause or resume. */
export function PopupDownloads(): JSX.Element {
  const lang = language();
  const text = WORDS[lang];
  const { connection, setConnection, data, setData } = usePolling();
  const [pending, setPending] = useState(false);
  const [problem, setProblem] = useState("");
  useColorScheme();

  async function change(run: () => Promise<unknown>): Promise<void> {
    setPending(true);
    setProblem("");
    try {
      await within(run());
      setData(await read());
    } catch (error) {
      if (isEngineOffError(error)) setConnection("offline");
      setProblem(text.failed);
    } finally {
      setPending(false);
    }
  }

  const mode = modeOf(data.items);
  const locked = connection !== "ready" || pending;
  const heading = headingOf(mode, data.items, text);
  const all = allOf(mode, text);

  return (
    <main className="popup-media" lang={lang}>
      <header className="popup-header">
        <h1>{text.title}</h1>
        <p className="down-speed" aria-label={text.speed}>
          <span>{text.speed}</span>
          <strong className="num">{data.speed === null ? "—" : speedText(data.speed, lang)}</strong>
        </p>
      </header>
      {connection === "offline" ? (
        <div className="popup-offline" role="alert">
          <span>{text.offline}</span>
        </div>
      ) : null}
      {problem === "" ? null : <p className="popup-alert" role="alert">{problem}</p>}
      <section aria-labelledby="down-title" className="media-section">
        <h2 id="down-title">{heading}</h2>
        {connection === "loading" ? <p className="media-empty" role="status">{text.loading}</p> : null}
        {connection === "ready" && data.items.length === 0 ? <p className="media-empty">{text.empty}</p> : null}
        {data.items.length > 0 ? (
          <ul aria-label={heading} className="media-list">
            {data.items.map((item) => (
              <Row
                disabled={locked}
                item={item}
                key={item.id}
                onChange={(row) => void change(() => call("PATCH", `/downloads/${row.id}`, { desired_state: row.desired === "paused" ? "running" : "paused" }))}
                text={text}
              />
            ))}
          </ul>
        ) : null}
      </section>
      <footer className="media-foot">
        <button className="media-foot-btn" disabled={locked || mode === "idle"} onClick={() => void change(all.run)} type="button">{all.label}</button>
        <button className="media-foot-btn" onClick={() => void openEnginePath("/")} type="button">{text.openApp}</button>
      </footer>
    </main>
  );
}
