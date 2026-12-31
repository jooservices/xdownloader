import { useCallback, useEffect, useState } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import type { Capabilities } from "./frame.ts";

export type User = components["schemas"]["User"];
export type Client = components["schemas"]["Client"];
export type SetupInput = { name: string; password: string; code?: string };
export type SetupResult =
  | { kind: "created"; user: User }
  | { kind: "failed"; code: string; status?: number };

export const CLIENTS_POLL_MS = 3000;

const DISMISSED_KEY = "xd.setup.dismissed";
const viaGlobal = (request: Request) => globalThis.fetch(request);
let setupDismissed = false;

function readDismissed(): boolean {
  return setupDismissed || globalThis.sessionStorage.getItem(DISMISSED_KEY) === "1";
}

function failureOf(error: unknown): SetupResult {
  if (error instanceof ProblemError) {
    return { kind: "failed", code: error.code, status: error.status };
  }
  return { kind: "failed", code: "engine.unreachable" };
}

/** Creates the first administrator once via POST /setup. Never logs or stores the password. */
export async function createFirstUser(input: SetupInput): Promise<SetupResult> {
  const body =
    input.code === undefined || input.code === ""
      ? { name: input.name, password: input.password }
      : { name: input.name, password: input.password, code: input.code };
  try {
    const reply = await api.POST("/setup", { body, fetch: viaGlobal });
    return reply.data === undefined
      ? { kind: "failed", code: "answer.empty" }
      : { kind: "created", user: reply.data };
  } catch (error) {
    return failureOf(error);
  }
}

export function useCreateFirstUser(): (input: SetupInput) => Promise<SetupResult> {
  return useCallback((input) => createFirstUser(input), []);
}

export async function readClients(): Promise<Client[]> {
  return (await api.GET("/clients", { fetch: viaGlobal })).data ?? [];
}

/** Polls GET /clients while active until an extension client is connected. */
export function useClients(active: boolean, pollMs = CLIENTS_POLL_MS): Client[] {
  const [clients, setClients] = useState<Client[]>([]);
  useEffect(() => {
    if (!active) {
      return undefined;
    }
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = () => {
      void readClients()
        .then(
          (list) => {
            if (!alive) {
              return;
            }
            setClients(list);
            if (!list.some((item) => item.kind === "extension")) {
              timer = setTimeout(poll, pollMs);
            }
          },
          () => {
            if (alive) {
              timer = setTimeout(poll, pollMs);
            }
          },
        );
    };
    poll();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [active, pollMs]);
  return clients;
}

/** True while the engine asks for the first user and the user has not chosen "Later" in this session. */
export function needsSetup(capabilities: Capabilities | undefined): boolean {
  return capabilities?.capabilities.includes("setup.needed") === true && !readDismissed();
}

export function dismissSetup(): void {
  setupDismissed = true;
  globalThis.sessionStorage.setItem(DISMISSED_KEY, "1");
}

export function resetSetupDismissed(): void {
  setupDismissed = false;
  globalThis.sessionStorage.removeItem(DISMISSED_KEY);
}
