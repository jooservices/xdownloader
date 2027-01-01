import {
  DEFAULT_POLICY,
  nameFromLink,
  onSite,
  readEngineOffMisses,
  siteOf,
  type CaptureMiss,
  type CapturePolicy,
  type PolicyStorageArea,
  type Reason,
} from "../../capture/policy.ts";

export type MissedSessionStore = Pick<PolicyStorageArea, "get">;

/** Combines session `engine_off` rows first, followed by missed rows from the engine. */
export function mergeMissed(engineOff: CaptureMiss[], fromEngine: CaptureMiss[]): CaptureMiss[] {
  return [...engineOff, ...fromEngine];
}

export type MissedAction = "verify" | "unskip" | "settings" | "type" | "force" | "options" | "app";

export interface MissedCopy {
  reason: string;
  action: MissedAction | null;
  actionLabel: string;
}

type Language = "vi" | "en";

const FIXED_COPY: Record<Exclude<Reason, "small" | "key" | "type">, Record<Language, MissedCopy>> = {
  human_check: { vi: { reason: "Trang đòi xác minh người thật", action: "verify", actionLabel: "Mở để xác minh" }, en: { reason: "The site asks you to prove you are human", action: "verify", actionLabel: "Open to verify" } },
  site: { vi: { reason: "Trang này trong danh sách bỏ qua", action: "unskip", actionLabel: "Bắt trang này" }, en: { reason: "This site is on the skip list", action: "unskip", actionLabel: "Capture this site" } },
  private: { vi: { reason: "Cửa sổ ẩn danh", action: "force", actionLabel: "Tải bằng app" }, en: { reason: "Private window", action: "force", actionLabel: "Use the app" } },
  inline: { vi: { reason: "Trình duyệt mở file này", action: "force", actionLabel: "Tải bằng app" }, en: { reason: "The browser opened this file", action: "force", actionLabel: "Use the app" } },
  once: { vi: { reason: "Link chỉ dùng một lần", action: null, actionLabel: "" }, en: { reason: "This link works only once", action: null, actionLabel: "" } },
  cookie: { vi: { reason: "Thiếu quyền cookie", action: "options", actionLabel: "Mở tùy chọn" }, en: { reason: "Cookie permission is missing", action: "options", actionLabel: "Open options" } },
  off: { vi: { reason: "Đang tắt bắt link", action: "settings", actionLabel: "Đổi mức" }, en: { reason: "Link capture is turned off", action: "settings", actionLabel: "Change limit" } },
  engine_off: { vi: { reason: "App không chạy", action: "app", actionLabel: "Mở app" }, en: { reason: "The app is not running", action: "app", actionLabel: "Open app" } },
};

function extensionOf(miss: Pick<CaptureMiss, "link" | "name">): string | null {
  const name = miss.name === "" ? nameFromLink(miss.link) : miss.name;
  const leaf = name.replace(/^.*[\\/]/, "");
  const dot = leaf.lastIndexOf(".");
  if (dot <= 0 || dot === leaf.length - 1) return null;
  return leaf.slice(dot + 1).toLowerCase();
}

function minimumBytes(policy: CapturePolicy | null, site: string): number {
  if (policy === null) return DEFAULT_POLICY.min_bytes;
  const host = siteOf(site);
  return policy.site_rules.find((rule) => onSite(host, rule.site))?.min_bytes ?? policy.min_bytes;
}

function sizeText(bytes: number): string {
  const scale = bytes >= 1_000_000 ? 1_000_000 : 1_000;
  const unit = scale === 1_000_000 ? "MB" : "KB";
  const amount = bytes / scale;
  const shown = Number.isInteger(amount) ? String(amount) : amount.toFixed(1);
  return `${shown} ${unit}`;
}

/** Gives the ticket's sentence and action for a missed reason in the requested language. */
function smallCopy(miss: CaptureMiss, policy: CapturePolicy | null, language: Language): MissedCopy {
  const size = sizeText(minimumBytes(policy, miss.site));
  return language === "vi"
    ? { reason: `Nhỏ hơn mức ${size}`, action: "settings", actionLabel: "Đổi mức" }
    : { reason: `Smaller than ${size}`, action: "settings", actionLabel: "Change limit" };
}

function keyCopy(policy: CapturePolicy | null, language: Language): MissedCopy {
  const key = policy?.bypass_key ?? DEFAULT_POLICY.bypass_key;
  const name = key === "ctrl" ? "Ctrl" : key === "shift" ? "Shift" : "Alt";
  return language === "vi"
    ? { reason: `Bạn giữ phím ${name} khi bấm`, action: "force", actionLabel: "Tải bằng app" }
    : { reason: `You held ${name} while clicking`, action: "force", actionLabel: "Use the app" };
}

function typeCopy(language: Language): MissedCopy {
  return language === "vi"
    ? { reason: "Loại file này không bắt", action: "type", actionLabel: "Luôn bắt loại này" }
    : { reason: "This file type is not captured", action: "type", actionLabel: "Always capture this type" };
}

export function copyForMiss(
  miss: CaptureMiss,
  policy: CapturePolicy | null,
  language: Language,
): MissedCopy {
  switch (miss.reason) {
    case "small": return smallCopy(miss, policy, language);
    case "key": return keyCopy(policy, language);
    case "type": return typeCopy(language);
    default: return FIXED_COPY[miss.reason][language];
  }
}

/** The updated skip list when the current page is allowed, or blocked, by the user. */
export function skipSitesAfterToggle(policy: CapturePolicy, site: string): string[] {
  const host = siteOf(site);
  if (host === "") return policy.skip_sites;
  const matches = policy.skip_sites.filter((rule) => onSite(host, rule));
  return matches.length > 0 ? policy.skip_sites.filter((rule) => !onSite(host, rule)) : [...policy.skip_sites, host];
}

/** Removes the matching skip entries; the API has no per-site allow exception for a parent rule. */
export function skipSitesAfterAllowing(policy: CapturePolicy, site: string): string[] {
  const host = siteOf(site);
  return host === "" ? policy.skip_sites : policy.skip_sites.filter((rule) => !onSite(host, rule));
}

/** Adds the file suffix to the current global capture types, if its name has one. */
export function typesAfterMiss(policy: CapturePolicy, miss: Pick<CaptureMiss, "link" | "name">): string[] | null {
  const ext = extensionOf(miss);
  if (ext === null) return null;
  return policy.types.some((type) => type.toLowerCase().replace(/^\./, "") === ext)
    ? policy.types
    : [...policy.types, ext];
}

/** Renders missed captures in the popup, always showing `engine_off` rows first. */
export async function showMissed(
  session: MissedSessionStore | undefined,
  fetchEngine: () => Promise<CaptureMiss[]>,
  list: HTMLUListElement,
): Promise<void> {
  const engineOff = await readEngineOffMisses(session);
  const engineRows = await fetchEngine().catch(() => [] as CaptureMiss[]);
  const rows = mergeMissed(engineOff, engineRows);
  list.replaceChildren();
  list.hidden = rows.length === 0;
  for (const row of rows) {
    const item = list.ownerDocument.createElement("li");
    item.textContent = `${row.name === "" ? row.link : row.name} — ${row.reason}`;
    list.append(item);
  }
}
