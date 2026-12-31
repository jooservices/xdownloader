// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Capabilities } from "./frame.ts";
import {
  CLIENTS_POLL_MS,
  createFirstUser,
  dismissSetup,
  needsSetup,
  readClients,
  resetSetupDismissed,
  useClients,
  useCreateFirstUser,
  type Client,
  type User,
} from "./setup.ts";
import { replyJson, replyProblem, stubRequest } from "./testkit.ts";

stubRequest();

const USER: User = {
  id: "us_00000000000000000000000001",
  name: "an",
  role: "admin",
  roots: ["downloads"],
  quota_bytes: null,
  bytes_per_sec: null,
  may_delete_files: true,
  disabled: false,
  last_seen_at: null,
};

const EXTENSION: Client = {
  id: "cl_1",
  name: "Chrome",
  kind: "extension",
  role: "member",
  scope: "add_only",
  created_at: "2026-12-22T20:00:00Z",
  last_used_at: null,
};

const CLI: Client = {
  id: "cl_2",
  name: "xdl",
  kind: "cli",
  role: "admin",
  scope: "all",
  created_at: "2026-12-22T20:00:00Z",
  last_used_at: null,
};

let calls: { method: string; path: string; body: unknown }[];
let onRequest: (method: string, path: string, body: unknown) => Response | Promise<Response>;

beforeEach(() => {
  calls = [];
  resetSetupDismissed();
  onRequest = () => replyProblem(404, "test.404");
  vi.stubGlobal("fetch", async (request: Request) => {
    const url = new URL(request.url);
    const text = await request.text();
    const body = text === "" ? undefined : (JSON.parse(text) as unknown);
    calls.push({ method: request.method, path: url.pathname, body });
    return onRequest(request.method, url.pathname, body);
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  stubRequest();
});

test("createFirstUser sends POST /setup without code on the local computer and returns the created user", async () => {
  onRequest = (method, path) => (method === "POST" && path === "/api/v1/setup" ? replyJson(USER, 201) : replyProblem(404));
  const result = await createFirstUser({ name: "an", password: "" });
  expect(result).toEqual({ kind: "created", user: USER });
  expect(calls).toEqual([{ method: "POST", path: "/api/v1/setup", body: { name: "an", password: "" } }]);
});

test("createFirstUser includes code when given from another device", async () => {
  onRequest = () => replyJson(USER, 201);
  const result = await createFirstUser({ name: "an", password: "mot hai ba bon", code: "482917" });
  expect(result).toEqual({ kind: "created", user: USER });
  expect(calls[0]?.body).toEqual({ name: "an", password: "mot hai ba bon", code: "482917" });
});

test("createFirstUser reports ProblemError codes, empty answers and unreachable engine", async () => {
  onRequest = () => replyProblem(409, "setup.done");
  expect(await createFirstUser({ name: "an", password: "" })).toEqual({ kind: "failed", code: "setup.done", status: 409 });

  onRequest = () => replyProblem(403, "setup.local_only");
  expect(await createFirstUser({ name: "an", password: "mot hai ba bon", code: "000000" })).toEqual({
    kind: "failed",
    code: "setup.local_only",
    status: 403,
  });

  onRequest = () => new Response(null, { status: 204 });
  expect(await createFirstUser({ name: "an", password: "" })).toEqual({ kind: "failed", code: "answer.empty" });

  onRequest = () => {
    throw new TypeError("down");
  };
  expect(await createFirstUser({ name: "an", password: "" })).toEqual({ kind: "failed", code: "engine.unreachable" });
});

test("useCreateFirstUser returns the setup submit function", async () => {
  onRequest = () => replyJson(USER, 201);
  let seen = "";
  function Probe() {
    const submit = useCreateFirstUser();
    return (
      <button
        type="button"
        onClick={() => void submit({ name: "an", password: "" }).then((r) => void (seen = r.kind))}
      >
        go
      </button>
    );
  }
  render(<Probe />);
  screen.getByRole("button", { name: "go" }).click();
  await waitFor(() => expect(seen).toBe("created"));
});

test("readClients returns the list from GET /clients or empty when body is missing", async () => {
  onRequest = () => replyJson([CLI, EXTENSION]);
  expect(await readClients()).toEqual([CLI, EXTENSION]);

  onRequest = () => new Response(null, { status: 204 });
  expect(await readClients()).toEqual([]);
});

test("useClients polls GET /clients while active until an extension connects, and ignores errors", async () => {
  vi.useFakeTimers();
  const replies: (() => Response)[] = [
    () => {
      throw new TypeError("down");
    },
    () => replyJson([CLI]),
    () => replyJson([CLI, EXTENSION]),
  ];
  onRequest = () => (replies.shift() ?? (() => replyJson([CLI, EXTENSION])))();

  function Probe(p: { active: boolean }) {
    const clients = useClients(p.active, CLIENTS_POLL_MS);
    return <output>{clients.map((c) => c.name).join(",")}</output>;
  }

  const { rerender } = render(<Probe active={false} />);
  expect(calls).toHaveLength(0);

  rerender(<Probe active />);
  await act(async () => {
    await Promise.resolve();
  });
  expect(calls).toHaveLength(1);
  expect(screen.getByRole("status").textContent).toBe("");

  await act(async () => {
    await vi.advanceTimersByTimeAsync(CLIENTS_POLL_MS);
  });
  expect(calls).toHaveLength(2);
  expect(screen.getByRole("status").textContent).toBe("xdl");

  await act(async () => {
    await vi.advanceTimersByTimeAsync(CLIENTS_POLL_MS);
  });
  expect(calls).toHaveLength(3);
  expect(screen.getByRole("status").textContent).toBe("xdl,Chrome");

  // Once an extension is connected, polling stops.
  await act(async () => {
    await vi.advanceTimersByTimeAsync(CLIENTS_POLL_MS * 3);
  });
  expect(calls).toHaveLength(3);
});

test("useClients ignores answers and errors that arrive after unmount", async () => {
  let resolveFirst!: (reply: Response) => void;
  let rejectSecond!: (error: unknown) => void;
  let count = 0;
  onRequest = () =>
    new Promise<Response>((resolve, reject) => {
      count += 1;
      if (count === 1) {
        resolveFirst = resolve;
      } else {
        rejectSecond = reject;
      }
    });

  function Probe() {
    const clients = useClients(true);
    return <output>{clients.length}</output>;
  }

  const first = render(<Probe />);
  await waitFor(() => expect(count).toBe(1));
  first.unmount();
  await act(async () => {
    resolveFirst(replyJson([EXTENSION]));
    await Promise.resolve();
  });

  const second = render(<Probe />);
  await waitFor(() => expect(count).toBe(2));
  second.unmount();
  await act(async () => {
    rejectSecond(new TypeError("down"));
    await Promise.resolve();
  });

  expect(count).toBe(2);
});

test("needsSetup checks setup.needed capability and respects dismissal", () => {
  const base: Capabilities = {
    version: "1.0.0",
    api: "v1",
    modules: [],
    capabilities: [],
    conflicts: [],
    local: true,
    user: { name: "", role: "admin" },
  };
  expect(needsSetup(undefined)).toBe(false);
  expect(needsSetup(base)).toBe(false);
  expect(needsSetup({ ...base, capabilities: ["setup.needed"] })).toBe(true);
  dismissSetup();
  expect(needsSetup({ ...base, capabilities: ["setup.needed"] })).toBe(false);
  resetSetupDismissed();
  expect(needsSetup({ ...base, capabilities: ["setup.needed"] })).toBe(true);
  // Persisted dismissal in sessionStorage survives a page reload within the same session.
  globalThis.sessionStorage.setItem("xd.setup.dismissed", "1");
  expect(needsSetup({ ...base, capabilities: ["setup.needed"] })).toBe(false);
  resetSetupDismissed();
  expect(needsSetup({ ...base, capabilities: ["setup.needed"] })).toBe(true);
});
