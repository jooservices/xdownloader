import type { Capabilities, Client, Connection, Root } from "@xdownloader/data";

export const TRY_URL = "https://github.com/jooservices/xdownloader/raw/main/README.md";
export const BROWSERS = ["Chrome", "Edge", "Firefox"] as const;
export type BrowserName = (typeof BROWSERS)[number];
export type Step = 0 | 1 | 2;
export type Step1Error = { field: "name" | "password" | "code" | "banner"; code: string };

export function writableRoots(roots: readonly Root[]): Root[] {
  return roots.filter((root) => root.writable);
}

/** The chosen folder: explicit pick, then engine default_root, then default root, then first writable root. */
export function pickDefaultRoot(roots: readonly Root[], saved: string | undefined, chosen: string): string {
  if (chosen !== "" && roots.some((root) => root.id === chosen)) {
    return chosen;
  }
  if (saved !== undefined && roots.some((root) => root.id === saved)) {
    return saved;
  }
  return (roots.find((root) => root.default) ?? roots[0])?.id ?? "";
}

export function rootById(roots: readonly Root[], id: string): Root | undefined {
  return roots.find((root) => root.id === id);
}

export function extensionClient(clients: readonly Client[]): Client | undefined {
  return clients.find((client) => client.kind === "extension");
}

export function isRemoteSetup(capabilities: Capabilities | undefined, forcedRemote: boolean): boolean {
  return forcedRemote || capabilities?.local === false;
}

/** True once the engine confirms setup is no longer needed, except in sample mode or right after step 1 finishes. */
export function isGuideDone(capabilities: Capabilities | undefined, created: boolean): boolean {
  return (
    capabilities !== undefined &&
    !capabilities.capabilities.includes("setup.needed") &&
    capabilities.version !== "sample" &&
    !created
  );
}

/** Before the first user exists, an unauthenticated event stream (signed_out) is expected and not an outage. */
export function isOffline(state: Connection, setupNeeded: boolean): boolean {
  return state !== "open" && !(state === "signed_out" && setupNeeded);
}

export function canJumpToStep(target: number, created: boolean, off: boolean): boolean {
  return !off && target >= 0 && target <= 2 && (target === 0 || created);
}

export function mapSetupError(code: string): Step1Error {
  if (code === "setup.local_only") {
    return { field: "code", code };
  }
  if (code === "password.weak") {
    return { field: "password", code };
  }
  return { field: "banner", code };
}

export function shouldSaveRoot(selected: string, current: string | undefined, ready = true): boolean {
  return ready && selected !== "" && selected !== current;
}
