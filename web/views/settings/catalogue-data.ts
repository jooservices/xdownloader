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
  { id: "general", title: "settings.general.title", words: ["settings.general.t2","settings.general.t25"], groups: [
    { title: "settings.general.t2", rows: [
      ["settings.general.t3", null, { kind: "choice", options: ["settings.general.t4", "settings.general.t5"], value: 0 }],
      ["settings.general.t6", null, { kind: "choice", options: ["settings.general.t7", "settings.general.t8", "settings.general.t9"], value: 0 }],
      ["settings.general.t10", null, { kind: "choice", options: ["settings.general.t11", "settings.general.t12", "settings.general.t13"], value: 0 }],
      ["settings.general.t14", null, { kind: "choice", options: ["settings.general.t15", "settings.general.t16", "settings.general.t17"], value: 1 }],
      ["settings.general.t18", null, { kind: "action", label: "settings.general.t19" }],
      ["settings.general.t20", null, { kind: "choice", options: ["settings.general.t21", "settings.general.t22"], value: 0 }],
      ["settings.general.t23", "settings.general.t24", { kind: "text", value: "Thêm link, Dừng tất cả" }],
    ] },
    { title: "settings.general.t25", rows: [
      ["settings.general.t26", "settings.general.t27", { kind: "switch", on: true }],
      ["settings.general.t28", null, { kind: "switch", on: true }],
      ["settings.general.t29", null, { kind: "switch", on: false }],
      ["settings.general.t30", null, { kind: "switch", on: true }],
    ] },
  ] },
  { id: "downloads", title: "settings.downloads.title", words: ["settings.downloads.t2","settings.downloads.t10","settings.downloads.t18","settings.downloads.t26","settings.downloads.t34"], groups: [
    { title: "settings.downloads.t2", rows: [
      ["settings.downloads.t3", null, { kind: "number", value: 3 }],
      ["settings.downloads.t4", "settings.downloads.t5", { kind: "number", value: 0 }],
      ["settings.downloads.t6", "settings.downloads.t7", { kind: "number", value: 0, unit: "settings.downloads.t8" }],
      ["settings.downloads.t9", null, { kind: "switch", on: true }],
    ] },
    { title: "settings.downloads.t10", rows: [
      ["settings.downloads.t11", null, { kind: "number", value: 10 }],
      ["settings.downloads.t12", null, { kind: "number", value: 30, unit: "settings.downloads.t13" }],
      ["settings.downloads.t14", null, { kind: "switch", on: true }],
      ["settings.downloads.t15", null, { kind: "switch", on: true }],
      ["settings.downloads.t16", "settings.downloads.t17", { kind: "switch", on: true }],
    ] },
    { title: "settings.downloads.t18", rows: [
      ["settings.downloads.t19", null, { kind: "text", value: "/volume1/Tai ve" }],
      ["settings.downloads.t20", null, { kind: "choice", options: ["settings.downloads.t21", "settings.downloads.t22", "settings.downloads.t23"], value: 0 }],
      ["settings.downloads.t24", null, { kind: "switch", on: true }],
      ["settings.downloads.t25", null, { kind: "text", value: ".dang-tai" }],
    ] },
    { title: "settings.downloads.t26", rows: [
      ["settings.downloads.t27", null, { kind: "switch", on: true }],
      ["settings.downloads.t28", null, { kind: "choice", options: ["settings.downloads.t29", "settings.downloads.t30", "settings.downloads.t31"], value: 0 }],
      ["settings.downloads.t32", null, { kind: "switch", on: true }],
      ["settings.downloads.t33", null, { kind: "switch", on: false }],
    ] },
    { title: "settings.downloads.t34", rows: [
      ["settings.downloads.t35", null, { kind: "switch", on: true }],
      ["settings.downloads.t36", null, { kind: "switch", on: false }],
      ["settings.downloads.t37", "settings.downloads.t38", { kind: "switch", on: true }],
      ["settings.downloads.t39", null, { kind: "switch", on: true }],
    ] },
  ] },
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
