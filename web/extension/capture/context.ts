import { proxyFor } from "./proxy.ts";

type ProxyResult = Awaited<ReturnType<typeof proxyFor>>;

export interface Header {
  name: string;
  value: string;
}

export interface RequestContext {
  headers: Header[];
  cookiePermission: boolean;
  proxy: ProxyResult;
}

export type RequestContextSource = Pick<
  chrome.downloads.DownloadItem,
  "url" | "finalUrl" | "referrer" | "incognito"
>;

function target(item: RequestContextSource): string {
  return item.finalUrl || item.url;
}

function webUrl(raw: string): URL | null {
  try {
    const url = new URL(raw);
    return url.protocol === "http:" || url.protocol === "https:" ? url : null;
  } catch {
    return null;
  }
}

async function cookiePermission(url: URL | null): Promise<boolean> {
  const permissions = globalThis.chrome?.permissions;
  if (url === null || permissions === undefined) return false;
  try {
    return await permissions.contains({ permissions: ["cookies"], origins: [`${url.origin}/*`] });
  } catch {
    return false;
  }
}

async function cookieHeader(url: URL | null, allowed: boolean): Promise<string | null> {
  const cookies = globalThis.chrome?.cookies;
  if (url === null || !allowed || cookies === undefined) return null;
  try {
    const rows = await cookies.getAll({ url: url.href });
    if (rows.length === 0) return null;
    return rows.map((row) => `${row.name}=${row.value}`).join("; ");
  } catch {
    return null;
  }
}

function valueHeader(name: string, value: string | undefined): Header | null {
  return value ? { name, value } : null;
}

function languageHeader(): Header | null {
  const nav = globalThis.navigator;
  const languages = nav?.languages?.filter((language) => language.length > 0) ?? [];
  const language = languages.join(",") || nav?.language || "";
  return valueHeader("Accept-Language", language);
}

function browserHeaders(item: RequestContextSource): Header[] {
  return [
    valueHeader("Referer", item.referrer),
    valueHeader("User-Agent", globalThis.navigator?.userAgent),
    languageHeader(),
  ].filter((header): header is Header => header !== null);
}

/** Reads only request context needed by a captured download; cookie access is permission gated. */
export async function contextFor(item: RequestContextSource): Promise<RequestContext> {
  const link = target(item);
  const url = webUrl(link);
  const proxy = item.incognito ? "unknown" : await proxyFor(link);
  const allowed = await cookiePermission(url);
  const cookie = item.incognito ? null : await cookieHeader(url, allowed);
  const headers = browserHeaders(item);
  if (cookie !== null) headers.unshift({ name: "Cookie", value: cookie });
  return { headers, cookiePermission: allowed, proxy };
}

/** Returns the browser context headers for the request, including cookies only with permission. */
export async function headersFor(item: RequestContextSource): Promise<Header[]> {
  return (await contextFor(item)).headers;
}
