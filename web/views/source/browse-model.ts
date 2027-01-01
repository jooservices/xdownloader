import type { EntryFailure, HostKeyInput, NewDownload, Remote, RemoteEntry, RemoteInput } from "@xdownloader/data";

/** A folder with more files than this is added only after the user agrees. */
export const MANY_FILES = 5000;

export const PROTOCOLS = ["ftp", "ftps", "sftp", "webdav", "s3"] as const;
export const PORTS: Record<Remote["protocol"], number> = { ftp: 21, ftps: 990, sftp: 22, webdav: 80, s3: 443 };
const WEBDAV_TLS_PORT = 443;

const segments = (path: string): string[] => path.split("/").filter((part) => part !== "");

export type Crumb = { name: string; path: string };

/** pub/linux gives pub and pub/linux; a path that starts with a slash keeps it. */
export function crumbs(path: string): Crumb[] {
  const lead = path.startsWith("/") ? "/" : "";
  const parts = segments(path);
  return parts.map((name, at) => ({ name, path: `${lead}${parts.slice(0, at + 1).join("/")}` }));
}

function scheme(remote: Remote): string {
  if (remote.protocol !== "webdav") return remote.protocol;
  return remote.port === WEBDAV_TLS_PORT ? "webdavs" : "webdav";
}

function hostOf(host: string): string {
  const bare = host.includes("@") ? host.slice(host.lastIndexOf("@") + 1) : host;
  return bare.includes(":") && !bare.startsWith("[") ? `[${bare}]` : bare;
}

const encoded = (path: string): string => segments(path).map(encodeURIComponent).join("/");

/** The full address of a file or folder. It never holds a user name or a password: the engine adds the credential by its id. */
export function remoteUrl(remote: Remote, path: string): string {
  const where = encoded(path);
  if (remote.protocol === "s3") return `s3://${remote.bucket ?? hostOf(remote.host)}/${where}`;
  return `${scheme(remote)}://${hostOf(remote.host)}:${remote.port}/${where}`;
}

/** The title of the panel: protocol://host. */
export const remoteTitle = (remote: Remote): string => `${remote.protocol}://${remote.host}`;

/** Where a file is saved below the save folder: the chosen folder and every folder between it and the file. pub/linux + pub/linux/iso/a.iso gives linux/iso. */
export function targetFolder(chosen: string, file: string): string {
  const above = Math.max(segments(chosen).length - 1, 0);
  return segments(file).slice(above, -1).join("/");
}

export function fileLink(remote: Remote, entry: RemoteEntry): NewDownload {
  return remote.credential === null ? { url: remoteUrl(remote, entry.path) } : { url: remoteUrl(remote, entry.path), credential: remote.credential };
}

export function folderLinks(remote: Remote, chosen: string, files: RemoteEntry[], root: string): NewDownload[] {
  return files.map((entry) => ({ ...fileLink(remote, entry), target: { root, folder: targetFolder(chosen, entry.path), name: entry.name } }));
}

export type Form = { protocol: Remote["protocol"]; name: string; host: string; port: number; user: string; path: string; bucket: string; region: string; password: string };

export function formOf(remote: Remote | undefined): Form {
  if (remote === undefined) return { protocol: "ftp", name: "", host: "", port: PORTS.ftp, user: "", path: "", bucket: "", region: "", password: "" };
  return { protocol: remote.protocol, name: remote.name, host: remote.host, port: remote.port, user: remote.user, path: remote.path, bucket: remote.bucket ?? "", region: remote.region ?? "", password: "" };
}

/** The body of POST or PATCH /remotes. The password is not in it: it goes to /credentials and only its id comes here. */
export function remoteBody(form: Form, credential: string | null): RemoteInput {
  const s3 = form.protocol === "s3";
  return {
    name: form.name.trim() === "" ? form.host.trim() : form.name.trim(),
    protocol: form.protocol,
    host: form.host.trim(),
    port: form.port,
    user: form.user.trim(),
    path: form.path.trim(),
    credential,
    bucket: s3 && form.bucket.trim() !== "" ? form.bucket.trim() : null,
    region: s3 && form.region.trim() !== "" ? form.region.trim() : null,
  };
}

export const formReady = (form: Form): boolean => form.host.trim() !== "" && form.port > 0;

const LOCALES = { vi: "vi-VN", en: "en-GB" } as const;

/** 20/12: the day and the month, as the design shows. */
export function shortDate(time: string | null, language: keyof typeof LOCALES): string {
  if (time === null) return "";
  const parts = new Intl.DateTimeFormat(LOCALES[language], { day: "2-digit", month: "2-digit" }).formatToParts(new Date(time));
  const by = Object.fromEntries(parts.map((part) => [part.type, part.value]));
  return `${by.day}/${by.month}`;
}

export type HostKeyPrompt = { fingerprint: string; kind: string; previous: string };

/** Read the SFTP host-key details out of a refusal, or undefined when the refusal is not trustable. */
export function hostKeyOf(failure: EntryFailure): HostKeyPrompt | undefined {
  if (failure.code !== "sftp.host_key") return undefined;
  const fingerprint = failure.values.fingerprint?.trim() ?? "";
  if (fingerprint === "") return undefined;
  return {
    fingerprint,
    kind: failure.values.kind?.trim() ?? "",
    previous: failure.values.previous?.trim() ?? "",
  };
}

/** Body for POST /remotes/{id}/host-keys: a changed key (one with a previous fingerprint) needs replace true. */
export function hostKeyBody(prompt: HostKeyPrompt): HostKeyInput {
  return prompt.previous === "" ? { fingerprint: prompt.fingerprint } : { fingerprint: prompt.fingerprint, replace: true };
}
