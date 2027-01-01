import { BridgeError } from "../bridge/port.ts";

export type BypassKey = "alt" | "ctrl" | "shift";

export type Reason =
  | "off"
  | "type"
  | "small"
  | "site"
  | "key"
  | "private"
  | "inline"
  | "once"
  | "human_check"
  | "engine_off"
  | "cookie";

export interface CaptureRule {
  site: string;
  types: string[];
  min_bytes: number;
  take_inline: boolean;
}

export interface Policy {
  enabled: boolean;
  types: string[];
  min_bytes: number;
  skip_sites: string[];
  hidden_button_sites: string[];
  bypass_key: BypassKey;
  private_windows: boolean;
  take_inline: boolean;
  clipboard: boolean;
  update_rules: boolean;
  site_rules: CaptureRule[];
}

export interface CapturePolicy extends Policy {
  revision: number;
}

export interface Seen {
  link: string;
  site: string;
  name: string;
  content_type: string | null;
  size: number | null;
  method: string;
  private: boolean;
  key_held: boolean;
  inline: boolean;
  once: boolean;
}

export type Decision = { kind: "take" } | { kind: "leave"; reason: Reason };

export interface CaptureMiss {
  at: string;
  link: string;
  page: string;
  name: string;
  site: string;
  reason: Reason;
}

export interface ModifierKeys {
  alt: boolean;
  ctrl: boolean;
  shift: boolean;
}

export interface PolicyStorageArea {
  get(keys: string | string[]): Promise<Record<string, unknown>>;
  set(items: Record<string, unknown>): Promise<void>;
}

export interface PolicyStoreDeps {
  call<T>(method: string, path: string, body?: unknown): Promise<T>;
  listen(kinds: string[], onEvent: (event: unknown) => void): void;
  local?: () => PolicyStorageArea | undefined;
  session?: () => PolicyStorageArea | undefined;
  now?: () => Date;
}

export interface PolicyStore {
  current(): Promise<CapturePolicy>;
  peek(): CapturePolicy;
  sync(): Promise<CapturePolicy>;
  apply(next: CapturePolicy): Promise<boolean>;
  reportMiss(miss: CaptureMiss): Promise<void>;
  recordEngineOff(miss: Omit<CaptureMiss, "reason">): Promise<void>;
  engineOffMisses(): Promise<CaptureMiss[]>;
  noteModifier(keys: ModifierKeys): void;
  isKeyHeld(key: BypassKey): boolean;
}

export const POLICY_CHANGED_EVENT = "capture.policy_changed";
export const POLICY_STORAGE_KEY = "capture_policy";
export const ENGINE_OFF_STORAGE_KEY = "capture_missed_engine_off";
export const MAX_MISSED = 100;
export const BYPASS_WINDOW_MS = 3_000;

export const DEFAULT_POLICY: CapturePolicy = {
  enabled: true,
  types: ["zip", "rar", "7z", "exe", "msi", "iso", "mp4", "mkv", "mp3", "pdf"],
  min_bytes: 512_000,
  skip_sites: [],
  hidden_button_sites: [],
  bypass_key: "alt",
  private_windows: false,
  take_inline: true,
  clipboard: false,
  update_rules: true,
  site_rules: [],
  revision: 1,
};

const MIME_BY_EXT: Record<string, readonly string[]> = {
  pdf: ["application/pdf"],
  mp3: ["audio/mpeg", "audio/mp3"],
  mp4: ["video/mp4"],
  mkv: ["video/x-matroska"],
  zip: ["application/zip", "application/x-zip-compressed"],
  rar: ["application/vnd.rar", "application/x-rar-compressed"],
  "7z": ["application/x-7z-compressed"],
  iso: ["application/x-iso9660-image"],
  exe: ["application/vnd.microsoft.portable-executable", "application/x-msdownload"],
  msi: ["application/x-msi"],
  flac: ["audio/flac"],
  m4a: ["audio/mp4"],
  ogg: ["audio/ogg"],
  wav: ["audio/wav"],
  aac: ["audio/aac"],
  opus: ["audio/opus"],
  webm: ["video/webm"],
  mov: ["video/quicktime"],
  avi: ["video/x-msvideo"],
};

const VALID_BYPASS_KEYS = new Set<string>(["alt", "ctrl", "shift"]);

/** Extracts a normalized lowercase hostname from a URL or site pattern. */
export function siteOf(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed === "") return "";
  if (trimmed.includes("://")) {
    try {
      return new URL(trimmed).hostname.replace(/\.+$/, "").toLowerCase();
    } catch {
      return "";
    }
  }
  const stripped = trimmed.replace(/^\*?\./, "");
  const cut = stripped.search(/[/?#:]/);
  const host = cut === -1 ? stripped : stripped.slice(0, cut);
  return host.replace(/\.+$/, "").toLowerCase();
}

/** True when `host` equals `site` or is a subdomain of `site`. */
export function onSite(host: string, site: string): boolean {
  const wanted = siteOf(site);
  if (wanted === "" || host === "") return false;
  return host === wanted || host.endsWith(`.${wanted}`);
}

/** True when the floating or inline offer button is hidden on `link`'s site. */
export function hiddenButtonSite(policy: Policy, link: string): boolean {
  const host = siteOf(link);
  return host !== "" && policy.hidden_button_sites.some((site) => onSite(host, site));
}

function lastPart(raw: string, pattern: string | RegExp): string {
  const parts = raw.split(pattern);
  return parts[parts.length - 1]!;
}

/** Extracts the last path segment from a URL, ignoring query string and fragment. */
export function nameFromLink(link: string): string {
  const clean = link.split("#", 1)[0]!.split("?", 1)[0]!;
  let path = clean;
  try {
    path = new URL(clean).pathname;
  } catch {
    // Fall back to the raw string when `link` is not an absolute URL.
  }
  return lastPart(path, "/");
}

function extFromSegment(segment: string): string | null {
  const base = lastPart(segment, /[\\/]/);
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || dot + 1 >= base.length) return null;
  return base.slice(dot + 1).toLowerCase();
}

export function mediaType(raw: string): string {
  return raw.split(";", 1)[0]!.trim().toLowerCase();
}

function mimeMatches(actual: string, pattern: string): boolean {
  return pattern.endsWith("*") ? actual.startsWith(pattern.slice(0, -1)) : actual === pattern;
}

function mimeForExt(ext: string): readonly string[] {
  return MIME_BY_EXT[ext] ?? [];
}

function matchesMimePattern(ext: string | null, mime: string | null, pattern: string): boolean {
  if (mime !== null && mimeMatches(mime, pattern)) return true;
  return ext !== null && mimeForExt(ext).some((candidate) => mimeMatches(candidate, pattern));
}

function listedType(ext: string | null, mime: string | null, rawWanted: string): boolean {
  const cleaned = mediaType(rawWanted);
  const wanted = cleaned.startsWith(".") ? cleaned.slice(1) : cleaned;
  if (wanted === "") return false;
  if (wanted === "*" || wanted === "*/*") return true;
  if (wanted.includes("/")) return matchesMimePattern(ext, mime, wanted);
  if (wanted === "audio" || wanted === "video") return matchesMimePattern(ext, mime, `${wanted}/*`);
  return ext === wanted || (mime !== null && mimeForExt(wanted).includes(mime));
}

function typeAllowed(types: string[], seen: Seen): boolean {
  if (types.length === 0) return false;
  const ext = extFromSegment(seen.name) ?? extFromSegment(nameFromLink(seen.link));
  const rawMime = seen.content_type === null ? "" : mediaType(seen.content_type);
  const mime = rawMime === "" ? null : rawMime;
  if (ext === null && mime === null) return !seen.inline;
  return types.some((wanted) => listedType(ext, mime, wanted));
}

function seenHost(seen: Seen): string {
  const explicit = siteOf(seen.site);
  return explicit === "" ? siteOf(seen.link) : explicit;
}

function effectiveRule(policy: Policy, host: string): Pick<CaptureRule, "types" | "min_bytes" | "take_inline"> {
  if (host === "") return policy;
  return policy.site_rules.find((candidate) => onSite(host, candidate.site)) ?? policy;
}

function checkEffective(policy: Policy, host: string, seen: Seen): Decision {
  const effective = effectiveRule(policy, host);
  if (seen.inline && !effective.take_inline) return { kind: "leave", reason: "inline" };
  if (!typeAllowed(effective.types, seen)) return { kind: "leave", reason: "type" };
  if (seen.size !== null && seen.size < effective.min_bytes) return { kind: "leave", reason: "small" };
  return { kind: "take" };
}

/**
 * Pure capture policy twin of Rust `decide`. Checks run in the fixed order:
 * `off`, `private`, `key`, `once`, `site`, `inline`, `type`, `small`.
 */
export function decide(policy: Policy, seen: Seen): Decision {
  if (!policy.enabled) return { kind: "leave", reason: "off" };
  if (seen.private && !policy.private_windows) return { kind: "leave", reason: "private" };
  if (seen.key_held) return { kind: "leave", reason: "key" };
  if (seen.once) return { kind: "leave", reason: "once" };
  const host = seenHost(seen);
  if (host !== "" && policy.skip_sites.some((site) => onSite(host, site))) {
    return { kind: "leave", reason: "site" };
  }
  return checkEffective(policy, host, seen);
}

/** True when the configured bypass modifier key is pressed on a UI event. */
export function modifierHeld(
  event: { altKey?: boolean; ctrlKey?: boolean; shiftKey?: boolean },
  key: BypassKey,
): boolean {
  if (key === "alt") return event.altKey === true;
  if (key === "ctrl") return event.ctrlKey === true;
  return event.shiftKey === true;
}

/** True when a bridge error means the engine or native host could not be reached. */
export function isEngineOffError(error: unknown): boolean {
  return error instanceof BridgeError && (error.code === "engine.not_started" || error.code === "host.missing");
}

function isStringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((entry) => typeof entry === "string");
}

function isCaptureRule(value: unknown): value is CaptureRule {
  if (typeof value !== "object" || value === null) return false;
  const row = value as Record<string, unknown>;
  return (
    typeof row.site === "string" &&
    isStringArray(row.types) &&
    typeof row.min_bytes === "number" &&
    row.min_bytes >= 0 &&
    typeof row.take_inline === "boolean"
  );
}

function hasPolicyFlags(row: Record<string, unknown>): boolean {
  return (
    typeof row.enabled === "boolean" &&
    typeof row.private_windows === "boolean" &&
    typeof row.take_inline === "boolean" &&
    typeof row.clipboard === "boolean" &&
    typeof row.update_rules === "boolean"
  );
}

function hasPolicyLists(row: Record<string, unknown>): boolean {
  return (
    isStringArray(row.types) &&
    isStringArray(row.skip_sites) &&
    isStringArray(row.hidden_button_sites) &&
    Array.isArray(row.site_rules) &&
    row.site_rules.every(isCaptureRule)
  );
}

/** Runtime type guard for a wire or cached `CapturePolicy`. */
export function isCapturePolicy(value: unknown): value is CapturePolicy {
  if (typeof value !== "object" || value === null) return false;
  const row = value as Record<string, unknown>;
  return (
    hasPolicyFlags(row) &&
    hasPolicyLists(row) &&
    typeof row.min_bytes === "number" &&
    row.min_bytes >= 0 &&
    typeof row.bypass_key === "string" &&
    VALID_BYPASS_KEYS.has(row.bypass_key) &&
    typeof row.revision === "number"
  );
}

/** Extracts an updated `CapturePolicy` from an engine `capture.policy_changed` event. */
export function policyFromEvent(event: unknown): CapturePolicy | null {
  if (typeof event !== "object" || event === null) return null;
  const row = event as { kind?: unknown; name?: unknown; data?: unknown };
  if (row.kind !== "module" || row.name !== POLICY_CHANGED_EVENT) return null;
  return isCapturePolicy(row.data) ? row.data : null;
}

/** Builds a `CaptureMiss` payload with normalized host and basename. */
export function buildMiss(
  seen: Pick<Seen, "link" | "site" | "name">,
  page: string,
  reason: Reason,
  now: () => Date = () => new Date(),
): CaptureMiss {
  const site = seen.site === "" ? siteOf(seen.link) : siteOf(seen.site);
  const name = seen.name === "" ? nameFromLink(seen.link) : seen.name;
  return {
    at: now().toISOString(),
    link: seen.link,
    page,
    name,
    site,
    reason,
  };
}

function isCaptureMiss(value: unknown): value is CaptureMiss {
  if (typeof value !== "object" || value === null) return false;
  const row = value as Record<string, unknown>;
  return (
    typeof row.at === "string" &&
    typeof row.link === "string" &&
    typeof row.page === "string" &&
    typeof row.name === "string" &&
    typeof row.site === "string" &&
    typeof row.reason === "string"
  );
}

/** Reads stored `engine_off` misses from a session storage area, newest first. */
export async function readEngineOffMisses(area: Pick<PolicyStorageArea, "get"> | undefined): Promise<CaptureMiss[]> {
  if (area === undefined) return [];
  try {
    const stored = await area.get(ENGINE_OFF_STORAGE_KEY);
    const raw = stored[ENGINE_OFF_STORAGE_KEY];
    return Array.isArray(raw) ? raw.filter(isCaptureMiss) : [];
  } catch {
    return [];
  }
}

/**
 * Maintains the extension's single unified capture policy: subscribes to engine events, caches the
 * latest policy in `storage.local` for offline use, tracks bypass-key presses, reports misses, and
 * keeps `engine_off` misses in `storage.session`.
 */
export function createPolicyStore(deps: PolicyStoreDeps): PolicyStore {
  const clock = deps.now ?? (() => new Date());
  let cached: CapturePolicy = DEFAULT_POLICY;
  let loadedFromLocal = false;
  let lastModifier: { keys: ModifierKeys; at: number } | null = null;

  async function saveLocal(policy: CapturePolicy): Promise<void> {
    try {
      await deps.local?.()?.set({ [POLICY_STORAGE_KEY]: policy });
    } catch {
      // Storage failure must not block capture decisions.
    }
  }

  async function loadLocal(): Promise<void> {
    if (loadedFromLocal) return;
    loadedFromLocal = true;
    try {
      const stored = await deps.local?.()?.get(POLICY_STORAGE_KEY);
      const found = stored?.[POLICY_STORAGE_KEY];
      if (isCapturePolicy(found) && found.revision >= cached.revision) cached = found;
    } catch {
      // Keep default policy if local storage cannot be read.
    }
  }

  async function apply(next: CapturePolicy): Promise<boolean> {
    if (next.revision < cached.revision) return false;
    cached = next;
    loadedFromLocal = true;
    await saveLocal(next);
    return true;
  }

  async function sync(): Promise<CapturePolicy> {
    await loadLocal();
    try {
      const fresh = await deps.call<unknown>("GET", "/capture-policy");
      if (isCapturePolicy(fresh)) await apply(fresh);
    } catch {
      // Engine unreachable: keep the last known policy from storage.local.
    }
    return cached;
  }

  async function current(): Promise<CapturePolicy> {
    await loadLocal();
    return cached;
  }

  async function recordEngineOff(miss: Omit<CaptureMiss, "reason">): Promise<void> {
    const area = deps.session?.();
    if (area === undefined) return;
    const rows = await readEngineOffMisses(area);
    const entry: CaptureMiss = { ...miss, reason: "engine_off" };
    const next: CaptureMiss[] = [entry, ...rows].slice(0, MAX_MISSED);
    try {
      await area.set({ [ENGINE_OFF_STORAGE_KEY]: next });
    } catch {
      // Session storage errors must not disturb browser downloads.
    }
  }

  async function reportMiss(miss: CaptureMiss): Promise<void> {
    if (miss.reason === "engine_off") {
      await recordEngineOff(miss);
      return;
    }
    try {
      await deps.call("POST", "/captures/missed", miss);
    } catch {
      // Offline engine: leave browser download undisturbed.
    }
  }

  deps.listen([], (event) => {
    const next = policyFromEvent(event);
    if (next !== null) void apply(next);
  });

  return {
    current,
    peek: () => cached,
    sync,
    apply,
    reportMiss,
    recordEngineOff,
    engineOffMisses: () => readEngineOffMisses(deps.session?.()),
    noteModifier(keys) {
      lastModifier = { keys, at: clock().getTime() };
    },
    isKeyHeld(key) {
      if (lastModifier === null) return false;
      if (clock().getTime() - lastModifier.at > BYPASS_WINDOW_MS) return false;
      return lastModifier.keys[key];
    },
  };
}
