import type { Key } from "@xdownloader/design/i18n";

export type Spec =
  | { kind: "switch"; on: boolean }
  | { kind: "number"; value: number; unit?: Key }
  | { kind: "text"; value: string; area?: boolean }
  | { kind: "choice"; options: Key[]; value: number }
  | { kind: "action" | "note"; label: Key }
  | { kind: "secret" };
export type RowDef = [label: Key, hint: Key | null, control: Spec];
export interface PageDef {
  id: string;
  title: Key;
  words: Key[];
  groups: { title: Key; rows: RowDef[] }[];
}

/** The settings of the design, one entry per page. The words are the ones of the sample data. */
export const PAGE_DEFS: PageDef[] = [
  { id: "capture", title: "settings.capture.title", words: ["settings.capture.t3","settings.capture.t10","settings.capture.t16","settings.capture.hint"], groups: [
    { title: "settings.capture.t3", rows: [
      ["settings.capture.t4", null, { kind: "switch", on: true }],
      ["settings.capture.t5", null, { kind: "text", value: "zip, rar, 7z, exe, msi, iso, mp4, mkv, mp3, pdf", area: true }],
      ["settings.capture.t6", null, { kind: "number", value: 512, unit: "settings.capture.t7" }],
      ["settings.capture.t8", null, { kind: "switch", on: true }],
      ["settings.capture.t9", null, { kind: "switch", on: false }],
    ] },
    { title: "settings.capture.t10", rows: [
      ["settings.capture.t11", null, { kind: "text", value: "bank.vn\nmail.google.com", area: true }],
      ["settings.capture.t12", null, { kind: "choice", options: ["settings.capture.t13", "settings.capture.t14", "settings.capture.t15"], value: 0 }],
    ] },
    { title: "settings.capture.t16", rows: [
      ["settings.capture.t17", "settings.capture.t18", { kind: "switch", on: true }],
      ["settings.capture.t19", null, { kind: "action", label: "settings.capture.t20" }],
    ] },
  ] },
  { id: "sites", title: "settings.sites.title", words: ["settings.sites.t2"], groups: [
    { title: "settings.sites.t2", rows: [
      ["settings.sites.t3", null, { kind: "text", value: "Mozilla/5.0" }],
      ["settings.sites.t4", null, { kind: "number", value: 2 }],
      ["settings.sites.t5", null, { kind: "switch", on: true }],
    ] },
  ] },
  { id: "accounts", title: "settings.accounts.title", words: ["settings.accounts.t2"], groups: [
    { title: "settings.accounts.t2", rows: [
      ["settings.accounts.t3", null, { kind: "action", label: "settings.accounts.t4" }],
      ["settings.accounts.t5", null, { kind: "switch", on: false }],
    ] },
  ] },
  { id: "proxy", title: "settings.proxy.title", words: ["settings.proxy.t2","settings.proxy.t10","settings.proxy.t17"], groups: [
    { title: "settings.proxy.t2", rows: [
      ["settings.proxy.t3", null, { kind: "choice", options: ["settings.proxy.t4", "settings.proxy.t5", "settings.proxy.t6", "settings.proxy.t7"], value: 0 }],
      ["settings.proxy.t8", null, { kind: "text", value: "socks5://10.0.0.2:1080" }],
      ["settings.proxy.t9", null, { kind: "text", value: "*.local, 192.168.*" }],
    ] },
    { title: "settings.proxy.t10", rows: [
      ["settings.proxy.t11", null, { kind: "action", label: "settings.proxy.t12" }],
      ["settings.proxy.t13", "settings.proxy.t14", { kind: "action", label: "settings.proxy.t12" }],
      ["settings.proxy.t15", "settings.proxy.t16", { kind: "switch", on: false }],
    ] },
    { title: "settings.proxy.t17", rows: [
      ["settings.proxy.t18", null, { kind: "choice", options: ["settings.proxy.t19", "settings.proxy.t20", "settings.proxy.t21"], value: 0 }],
    ] },
  ] },
  { id: "backup", title: "settings.backup.title", words: ["settings.backup.t2","settings.backup.t9"], groups: [
    { title: "settings.backup.t2", rows: [
      ["settings.backup.t3", "settings.backup.t4", { kind: "switch", on: true }],
      ["settings.backup.t5", null, { kind: "action", label: "settings.backup.t6" }],
      ["settings.backup.t7", null, { kind: "action", label: "settings.backup.t8" }],
    ] },
    { title: "settings.backup.t9", rows: [
      ["settings.backup.t10", null, { kind: "action", label: "settings.backup.t11" }],
      ["settings.backup.t12", "settings.backup.t13", { kind: "action", label: "settings.backup.t14" }],
      ["settings.backup.t15", null, { kind: "action", label: "settings.backup.t16" }],
    ] },
  ] },
  { id: "access", title: "settings.access.title", words: ["settings.access.t2","settings.access.t12","settings.access.t17"], groups: [
    { title: "settings.access.t2", rows: [
      ["settings.access.t3", null, { kind: "switch", on: true }],
      ["settings.access.t4", null, { kind: "number", value: 8443 }],
      ["settings.access.t5", "settings.access.t6", { kind: "note", label: "settings.access.t7" }],
      ["settings.access.t8", null, { kind: "number", value: 15, unit: "settings.access.t9" }],
      ["settings.access.t10", null, { kind: "action", label: "settings.access.t11" }],
    ] },
    { title: "settings.access.t12", rows: [
      ["settings.access.t13", null, { kind: "action", label: "settings.access.t14" }],
      ["settings.access.t15", null, { kind: "action", label: "settings.access.t16" }],
    ] },
    { title: "settings.access.t17", rows: [
      ["settings.access.t18", null, { kind: "switch", on: true }],
      ["settings.access.t19", null, { kind: "switch", on: false }],
      ["settings.access.t20", null, { kind: "switch", on: false }],
      ["settings.access.t21", "settings.access.t22", { kind: "switch", on: true }],
      ["settings.access.t23", null, { kind: "action", label: "settings.access.t24" }],
    ] },
  ] },
  { id: "notify", title: "settings.notify.title", words: ["settings.notify.t2"], groups: [
    { title: "settings.notify.t2", rows: [
      ["settings.notify.t3", "settings.notify.t4", { kind: "action", label: "settings.notify.t5" }],
      ["settings.notify.t6", null, { kind: "text", value: "an@example.com" }],
      ["settings.notify.t7", "settings.notify.t8", { kind: "action", label: "settings.notify.t9" }],
    ] },
  ] },
  { id: "about", title: "settings.about.title", words: ["settings.about.t2","settings.about.t7"], groups: [
    { title: "settings.about.t2", rows: [
      ["settings.about.t3", null, { kind: "action", label: "settings.about.t4" }],
      ["settings.about.t5", null, { kind: "action", label: "settings.about.t6" }],
    ] },
    { title: "settings.about.t7", rows: [
      ["settings.about.t8", null, { kind: "choice", options: ["settings.about.t9", "settings.about.t10"], value: 0 }],
      ["settings.about.t11", null, { kind: "action", label: "settings.about.t12" }],
    ] },
  ] },
  { id: "ai", title: "settings.ai.title", words: ["settings.ai.t3","settings.ai.t14","settings.ai.hint"], groups: [
    { title: "settings.ai.t3", rows: [
      ["settings.ai.t4", null, { kind: "switch", on: true }],
      ["settings.ai.t5", null, { kind: "choice", options: ["settings.ai.t6", "settings.ai.t7", "settings.ai.t8", "settings.ai.t9", "settings.ai.t10"], value: 0 }],
      ["settings.ai.t11", null, { kind: "text", value: "http://192.168.1.20:11434" }],
      ["settings.ai.t12", "settings.ai.t13", { kind: "secret" }],
    ] },
    { title: "settings.ai.t14", rows: [
      ["settings.ai.t15", null, { kind: "number", value: 5, unit: "settings.ai.t16" }],
      ["settings.ai.t17", "settings.ai.t18", { kind: "note", label: "settings.ai.t19" }],
      ["settings.ai.t20", null, { kind: "switch", on: true }],
      ["settings.ai.t21", null, { kind: "action", label: "settings.ai.t22" }],
    ] },
  ] },
];
