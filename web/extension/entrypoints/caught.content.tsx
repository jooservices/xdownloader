import { useEffect, useState, type JSX } from "react";
import { createRoot } from "react-dom/client";
import tokens from "@xdownloader/design/tokens.css?raw";
import {
  NOTICE_MS,
  type CaughtModel,
  type HideWire,
  type HostWire,
  type Language,
  type NoticeFacts,
  type Scheme,
  type ShowWire,
  decorate,
  detailLine,
  handBackShown,
  noticeFacts,
  visibleFor,
  words,
} from "../capture/notice.ts";
import caughtCss from "./caught.css?raw";

export interface PageLink {
  postMessage(message: unknown): void;
  onMessage: { addListener(callback: (message: unknown) => void): void };
  onDisconnect: { addListener(callback: () => void): void };
}

export interface NoticeEnv {
  language: Language;
  scheme: Scheme;
  href: string;
  now(): number;
}

export interface CaughtState {
  items: CaughtModel[];
  lost: boolean;
  cookieHelp: boolean;
  cookieHelpRevision: number;
}

const HOST_STYLE = [
  "all:initial",
  "position:fixed",
  "top:12px",
  "right:12px",
  "z-index:2147483647",
  "width:min(370px, calc(100vw - 24px))",
  "display:block",
  "box-sizing:border-box",
  "pointer-events:none",
].join(";");

export function shadowCss(tokensCss: string, extra: string): string {
  return `${tokensCss.replace(/@import[^;]*;/g, "").replaceAll(":root", ":host")}\n${extra}`;
}

export function Caught({
  notice,
  onView,
  onBrowser,
}: {
  notice: CaughtModel;
  onView: () => void;
  onBrowser: () => void;
}): JSX.Element {
  const text = words(notice.language);
  const detail = detailLine(notice.name, notice.size, notice.language);
  return (
    <article className="notice">
      <span className="notice-ok" aria-hidden="true">
        <Mark />
      </span>
      <div>
        <span className="strong" role="status">
          {text.title}
        </span>
        {detail === "" ? null : <span className="sub clip">{detail}</span>}
      </div>
      <div className="acts">
        <button type="button" className="btn btn-default" onClick={onView}>
          {text.view}
        </button>
        <BrowserButton notice={notice} label={text.browser} onBrowser={onBrowser} />
      </div>
      {notice.unreachable ? (
        <p className="lost" id={`${notice.downloadId}-lost`} role="alert">
          {text.lost}
        </p>
      ) : null}
    </article>
  );
}

function BrowserButton({
  notice,
  label,
  onBrowser,
}: {
  notice: CaughtModel;
  label: string;
  onBrowser: () => void;
}): JSX.Element | null {
  if (!handBackShown(notice.method, notice.once, notice.link)) return null;
  return (
    <button type="button" className="btn btn-subtle" disabled={browserLocked(notice)} onClick={onBrowser} {...lostProps(notice)}>
      {label}
    </button>
  );
}

function CookiePermissionHelp({ language }: { language: Language }): JSX.Element {
  return (
    <p className="notice cookie-help" role="alert">
      {words(language).cookieHelp}
    </p>
  );
}

function lostProps(notice: CaughtModel): { "aria-describedby": string } | Record<string, never> {
  if (!notice.unreachable) return {};
  return { "aria-describedby": `${notice.downloadId}-lost` };
}

function browserLocked(notice: CaughtModel): boolean {
  return notice.unreachable || notice.revision === null || notice.downloadId === "";
}

function Mark(): JSX.Element {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M5 12.5 9.2 17 19 7" />
    </svg>
  );
}

export function applyHostMessage(state: CaughtState, message: unknown, env: NoticeEnv): CaughtState {
  const parsed = parseHost(message);
  if (parsed === null) return state;
  if (parsed.type === "health") return applyHealth(state, parsed.unreachable, env.now());
  if (parsed.type === "hide") return hideNotice(state, parsed.downloadId);
  if (parsed.type === "cookie-help") return { ...state, cookieHelp: true, cookieHelpRevision: state.cookieHelpRevision + 1 };
  return applyShow(state, parsed.notice, env);
}

function CaughtApp({
  link,
  env,
  bind,
}: {
  link: PageLink;
  env: NoticeEnv;
  bind: (apply: (message: unknown) => void) => void;
}): JSX.Element {
  const [state, setState] = useState<CaughtState>({ items: [], lost: false, cookieHelp: false, cookieHelpRevision: 0 });
  useEffect(() => {
    bind((message) => {
      setState((current) => applyHostMessage(current, message, env));
    });
  }, [bind, env]);
  useEffect(() => {
    const timers = state.items.flatMap((item) => arm(item, state.lost, env, setState));
    return () => {
      for (const timer of timers) clearTimeout(timer);
    };
  }, [state, env]);
  useEffect(() => {
    if (!state.cookieHelp) return;
    const timer = window.setTimeout(() => setState((current) => ({ ...current, cookieHelp: false })), NOTICE_MS);
    return () => window.clearTimeout(timer);
  }, [state.cookieHelpRevision]);
  return (
    <div className="stack">
      {state.cookieHelp ? <CookiePermissionHelp language={env.language} /> : null}
      {state.items.map((notice) => (
        <Caught
          key={notice.downloadId === "" ? `open:${String(notice.shownAt)}` : notice.downloadId}
          notice={notice}
          onView={() => link.postMessage({ type: "view", downloadId: notice.downloadId })}
          onBrowser={() => link.postMessage({ type: "browser", downloadId: notice.downloadId })}
        />
      ))}
    </div>
  );
}

export function startCaught(link: PageLink, env: NoticeEnv, doc: Document): ShadowRoot {
  const host = doc.createElement("div");
  host.id = "xdl-caught";
  host.lang = env.language;
  host.setAttribute("data-mantine-color-scheme", env.scheme);
  host.style.cssText = HOST_STYLE;
  const shadow = host.attachShadow({ mode: "closed" });
  const style = doc.createElement("style");
  style.textContent = shadowCss(tokens, caughtCss);
  const mount = doc.createElement("div");
  shadow.append(style, mount);
  const root = createRoot(mount);
  const deliver = queue(link);
  root.render(<CaughtApp link={link} env={env} bind={deliver.bind} />);
  const onClick = (event: MouseEvent): void => {
    if (event.altKey || event.ctrlKey || event.shiftKey) {
      link.postMessage({ type: "bypass", alt: event.altKey, ctrl: event.ctrlKey, shift: event.shiftKey });
    }
  };
  doc.addEventListener("click", onClick, true);
  link.onDisconnect.addListener(() => {
    doc.removeEventListener("click", onClick, true);
    root.unmount();
    host.remove();
  });
  doc.documentElement.append(host);
  link.postMessage({ type: "ready", href: env.href });
  return shadow;
}

function queue(link: PageLink): { bind: (apply: (message: unknown) => void) => void } {
  const queued: unknown[] = [];
  let apply: ((message: unknown) => void) | null = null;
  link.onMessage.addListener((message) => {
    if (apply === null) queued.push(message);
    else apply(message);
  });
  return {
    bind(next) {
      apply = next;
      const pending = queued.splice(0, queued.length);
      for (const message of pending) next(message);
    },
  };
}

function arm(
  item: CaughtModel,
  lost: boolean,
  env: NoticeEnv,
  setState: (update: (current: CaughtState) => CaughtState) => void,
): number[] {
  const wait = visibleFor(item.shownAt, env.now(), lost);
  if (wait === null) return [];
  return [window.setTimeout(() => setState((current) => hideNotice(current, item.downloadId)), wait)];
}

function hideNotice(state: CaughtState, downloadId: string): CaughtState {
  return {
    lost: state.lost,
    items: state.items.filter((item) => item.downloadId !== downloadId),
    cookieHelp: state.cookieHelp,
    cookieHelpRevision: state.cookieHelpRevision,
  };
}

function applyShow(state: CaughtState, notice: NoticeFacts, env: NoticeEnv): CaughtState {
  const next = decorate(notice, env.language, env.scheme, state.lost);
  const items = state.items.filter((item) => item.downloadId !== next.downloadId);
  items.push(next);
  return { lost: state.lost, items, cookieHelp: state.cookieHelp, cookieHelpRevision: state.cookieHelpRevision };
}

function applyHealth(state: CaughtState, lost: boolean, now: number): CaughtState {
  const items = state.items.map((item) => retint(item, lost, now));
  if (state.lost === lost && sameItems(state.items, items)) return state;
  return { lost, items, cookieHelp: state.cookieHelp, cookieHelpRevision: state.cookieHelpRevision };
}

function retint(item: CaughtModel, lost: boolean, now: number): CaughtModel {
  const shownAt = renew(item.shownAt, lost, now);
  if (item.unreachable === lost && shownAt === item.shownAt) return item;
  return { ...item, unreachable: lost, shownAt };
}

function renew(shownAt: number, lost: boolean, now: number): number {
  if (lost) return shownAt;
  return NOTICE_MS - (now - shownAt) > 0 ? shownAt : now;
}

function sameItems(before: CaughtModel[], after: CaughtModel[]): boolean {
  return after.every((item, index) => item === before[index]);
}

function parseHost(message: unknown): HostWire | null {
  if (typeof message !== "object" || message === null) return null;
  const row = message as Record<string, unknown>;
  if (row.type === "show") return showWire(row.notice);
  if (row.type === "health") return healthWire(row.unreachable);
  if (row.type === "hide") return hideWire(row.downloadId);
  if (row.type === "cookie-help") return { type: "cookie-help" };
  return null;
}

function showWire(value: unknown): ShowWire | null {
  const notice = noticeFacts(value);
  if (notice === null) return null;
  return { type: "show", notice };
}

function healthWire(value: unknown): HostWire | null {
  if (typeof value !== "boolean") return null;
  return { type: "health", unreachable: value };
}

function hideWire(value: unknown): HideWire | null {
  if (typeof value !== "string") return null;
  return { type: "hide", downloadId: value };
}
