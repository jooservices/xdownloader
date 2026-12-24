import type { Key } from "@xdownloader/design/i18n";
import type { Download, DownloadChange } from "@xdownloader/data";

type Extras = Download["extras"];
type Proxy = NonNullable<Extras["proxy"]>;
type Header = Extras["headers"][number];
export type When = Extras["when_done"];
export type Priority = "1" | "0" | "-1";

export const NO_LIMIT = 100;
const MEGABYTE = 1_000_000;

// What the fields of the dialog hold. Text fields hold text; "" means the automatic value.
export type Form = {
  url: string;
  connections: number;
  priority: Priority;
  limit: number;
  lane: string;
  proxy: string;
  credential: string;
  headers: string;
  checksum: string;
  stopQueue: boolean;
  whenDone: When;
  startAt: string;
  note: string;
};

export type Built = { change: DownloadChange } | { bad: Key };

const SCHEMES = ["http", "https", "socks4", "socks5"] as const;
const two = (n: number): string => String(n).padStart(2, "0");

export function proxyText(proxy: Proxy | null): string {
  if (proxy === null) {
    return "";
  }
  if (proxy.host === undefined) {
    return proxy.type === "pac" ? (proxy.pac_url ?? "pac") : proxy.type;
  }
  return `${proxy.type}://${proxy.host}${proxy.port === undefined ? "" : `:${proxy.port}`}`;
}

export function parseProxy(text: string, was: Proxy | null): Proxy | null | undefined {
  const bypass = was?.bypass ?? [];
  if (text === "") {
    return null;
  }
  if (text === "system") {
    return { type: "system", bypass };
  }
  const found = /^(\w+):\/\/([^/:\s]+)(?::(\d{1,5}))?$/.exec(text);
  const type = SCHEMES.find((scheme) => scheme === found?.[1]);
  if (found === null || type === undefined) {
    return undefined;
  }
  return found[3] === undefined
    ? { type, host: found[2] as string, bypass }
    : { type, host: found[2] as string, port: Number(found[3]), bypass };
}

export const headersText = (headers: Header[]): string =>
  headers.map((header) => `${header.name}: ${header.value}`).join("\n");

export function parseHeaders(text: string): Header[] | undefined {
  const lines = text.split("\n").filter((line) => line.trim() !== "");
  const headers = lines.map((line) => {
    const at = line.indexOf(":");
    return { name: line.slice(0, Math.max(at, 0)).trim(), value: line.slice(at + 1).trim() };
  });
  return headers.every((header) => header.name !== "" && !header.name.includes(" ")) ? headers : undefined;
}

// The field of a native "datetime-local" input is the local time without a zone.
export function localTime(iso: string | null): string {
  if (iso === null) {
    return "";
  }
  const d = new Date(iso);
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}T${two(d.getHours())}:${two(d.getMinutes())}`;
}

export function toForm(d: Download): Form {
  const { plan, extras } = d;
  return {
    url: d.url,
    connections: plan.connections ?? 0,
    priority: String(plan.priority) as Priority,
    limit: plan.bytes_per_sec === null ? NO_LIMIT : Math.min(NO_LIMIT, Math.max(1, Math.round(plan.bytes_per_sec / MEGABYTE))),
    lane: extras.lane ?? "",
    proxy: proxyText(extras.proxy),
    credential: extras.credential ?? "",
    headers: headersText(extras.headers),
    checksum: extras.checksum?.value ?? "",
    stopQueue: extras.stop_queue_after,
    whenDone: extras.when_done,
    startAt: localTime(extras.start_at),
    note: d.note,
  };
}

// A field the user did not touch keeps exactly what the download has, so nothing is lost by writing it back.
function kept<K extends keyof Form, T>(now: Form, was: Form, key: K, old: T, make: (value: Form[K]) => T): T {
  return now[key] === was[key] ? old : make(now[key]);
}

const orNull = (value: string): string | null => (value === "" ? null : value);

function plan(now: Form, was: Form, d: Download): Download["plan"] {
  return {
    connections: kept(now, was, "connections", d.plan.connections, (n) => (n === 0 ? null : n)),
    bytes_per_sec: kept(now, was, "limit", d.plan.bytes_per_sec, (n) => (n >= NO_LIMIT ? null : n * MEGABYTE)),
    queue: d.plan.queue,
    priority: kept(now, was, "priority", d.plan.priority, (p) => Number(p) as -1 | 0 | 1),
  };
}

function checksum(value: string): Extras["checksum"] {
  return value === "" ? null : { algorithm: "sha256", value: value.trim().toLowerCase() };
}

function startAt(value: string): string | null | undefined {
  const time = new Date(value);
  return value === "" ? null : Number.isNaN(time.getTime()) ? undefined : time.toISOString();
}

type Parsed = { bad: Key } | { proxy: Extras["proxy"]; headers: Header[]; start: string | null };

function parsed(now: Form, was: Form, old: Extras): Parsed {
  const proxy = kept(now, was, "proxy", old.proxy, (text) => parseProxy(text, old.proxy));
  const headers = kept(now, was, "headers", old.headers, parseHeaders);
  const start = kept(now, was, "startAt", old.start_at, startAt);
  if (proxy === undefined) {
    return { bad: "properties.proxy_bad" };
  }
  if (headers === undefined) {
    return { bad: "properties.headers_bad" };
  }
  return start === undefined ? { bad: "properties.start_bad" } : { proxy, headers, start };
}

export function toChange(now: Form, was: Form, d: Download): Built {
  const old = d.extras;
  const p = parsed(now, was, old);
  if ("bad" in p) {
    return p;
  }
  const extras: Extras = {
    ...old,
    lane: kept(now, was, "lane", old.lane, orNull),
    proxy: p.proxy,
    credential: kept(now, was, "credential", old.credential, orNull),
    headers: p.headers,
    checksum: kept(now, was, "checksum", old.checksum, checksum),
    stop_queue_after: now.stopQueue,
    when_done: now.whenDone,
    start_at: p.start,
  };
  const url = now.url === was.url ? {} : { url: now.url };
  const note = now.note === was.note ? {} : { note: now.note };
  return { change: { plan: plan(now, was, d), extras, ...url, ...note } };
}
