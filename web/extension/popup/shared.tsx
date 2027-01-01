import { useEffect, type JSX } from "react";
import { call } from "../bridge/port.ts";
import { isCapturePolicy, siteOf, type CapturePolicy } from "../capture/policy.ts";
import { askEngineOrigin } from "../capture/relay.ts";

export type Language = "vi" | "en";
export type Connection = "loading" | "ready" | "offline";
export type TabSummary = { id?: number | undefined; url?: string | undefined; incognito?: boolean | undefined };

export const POLL_MS = 5_000;
export const REQUEST_TIMEOUT_MS = 5_000;

export function language(): Language {
  const locale = globalThis.chrome?.i18n?.getUILanguage?.() ?? globalThis.navigator?.language ?? "en";
  return locale.toLowerCase().startsWith("vi") ? "vi" : "en";
}

export function useColorScheme(): void {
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

export function within<T>(promise: Promise<T>): Promise<T> {
  let timer: number | undefined;
  const timeout = new Promise<never>((_resolve, reject) => {
    timer = window.setTimeout(() => reject(new Error("engine.timeout")), REQUEST_TIMEOUT_MS);
  });
  return Promise.race([promise, timeout]).finally(() => window.clearTimeout(timer));
}

export function activeTab(): Promise<TabSummary | undefined> {
  return globalThis.chrome.tabs.query({ active: true, currentWindow: true }).then((tabs) => tabs[0]).catch(() => undefined);
}

export async function readPolicy(): Promise<CapturePolicy | null> {
  try {
    const value = await within(call<unknown>("GET", "/capture-policy"));
    return isCapturePolicy(value) ? value : null;
  } catch {
    return null;
  }
}

export function webSite(raw: string): string {
  try {
    const url = new URL(raw);
    return url.protocol === "http:" || url.protocol === "https:" ? siteOf(url.hostname) : "";
  } catch {
    return "";
  }
}

export async function openEnginePath(path: string): Promise<boolean> {
  try {
    await within(call("GET", "/health"));
    const origin = await askEngineOrigin((message) => globalThis.chrome.runtime.sendMessage(message));
    if (origin === undefined) return false;
    await globalThis.chrome.tabs.create({ url: new URL(path, origin).href });
    return true;
  } catch {
    return false;
  }
}

export function CaptureSwitch(p: {
  checked: boolean;
  disabled: boolean;
  onToggle(): void;
  language: Language;
  label?: string;
}): JSX.Element {
  const label = p.label ?? (p.language === "vi" ? "Bắt link trên trang này" : "Capture links on this site");
  return (
    <button
      aria-checked={p.checked}
      aria-label={label}
      className="capture-switch"
      disabled={p.disabled}
      onClick={p.onToggle}
      role="switch"
      type="button"
    >
      <span className="switch-label">{label}</span>
      <span aria-hidden="true" className="switch-track"><span className="switch-thumb" /></span>
    </button>
  );
}
