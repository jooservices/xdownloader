import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { JSX } from "react";
import { addLinks, createCredential, createRemote, deleteRemote, readRemotes, readTree, trustHostKey, updateRemote, useEntries, useRemoteBoard, type Remote, type RemoteEntry } from "./remotes.ts";
import { replyJson, replyProblem } from "./testkit.ts";
import { store } from "./store.ts";

vi.mock("./events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }) }));

const remote: Remote = { id: "rm_1", name: "ftp.vnu.edu.vn", protocol: "ftp", host: "ftp.vnu.edu.vn", port: 21, user: "an", path: "pub/linux", credential: null, bucket: null, region: null };
const dir = (path: string): RemoteEntry => ({ name: path.split("/").at(-1) ?? "", path, folder: true, size: null, modified_at: null });
const file = (path: string): RemoteEntry => ({ name: path.split("/").at(-1) ?? "", path, folder: false, size: 5, modified_at: null });

type Handler = (request: Request) => Response | Promise<Response>;
let handlers: Record<string, Handler>;
let sent: { method: string; path: string; query: string; body?: unknown }[];

beforeEach(() => {
  store.setConnection("open");
  sent = [];
  handlers = {};
  vi.stubGlobal("fetch", async (request: Request) => {
    const url = new URL(request.url);
    const entry: (typeof sent)[number] = { method: request.method, path: url.pathname, query: url.search };
    if (request.method !== "GET" && request.method !== "DELETE") entry.body = await request.clone().json();
    sent.push(entry);
    const handler = handlers[`${request.method} ${url.pathname}`];
    return handler === undefined ? replyProblem(404, "test.missing") : handler(request);
  });
});
afterEach(() => {
  cleanup();
  store.setConnection("open");
  vi.unstubAllGlobals();
});

function Probe(p: { id: string; path: string }): JSX.Element {
  const board = useRemoteBoard();
  const entries = useEntries(p.id, p.path);
  let text: string = entries.status;
  if (entries.status === "ready") text = `ready:${entries.items.map((item) => item.name).join(",")}:${entries.next}:${entries.busy}`;
  if (entries.status === "failed") text = `failed:${entries.failure.code}`;
  return (
    <>
      <p>{board.status}:{board.items.map((item) => item.id).join(",")}</p>
      <output>{text}</output>
      <button onClick={() => (entries.status === "ready" ? entries.more() : entries.status === "failed" ? entries.retry() : undefined)}>act</button>
      <button onClick={() => { if (entries.status === "ready") { entries.more(); entries.more(); } }}>twice</button>
    </>
  );
}
const out = (): string => screen.getByRole("status").textContent ?? "";

test("remotes are read, created, changed and deleted through /remotes", async () => {
  handlers["GET /api/v1/remotes"] = () => replyJson([remote]);
  handlers["POST /api/v1/remotes"] = () => replyJson(remote, 201);
  handlers["PATCH /api/v1/remotes/rm_1"] = () => replyJson(remote);
  handlers["DELETE /api/v1/remotes/rm_1"] = () => new Response(null, { status: 204 });
  expect(await readRemotes()).toEqual([remote]);
  const { id: _id, ...input } = remote;
  expect(await createRemote(input)).toEqual({ kind: "saved" });
  expect(await updateRemote("rm_1", { name: "x" })).toEqual({ kind: "saved" });
  expect(await deleteRemote("rm_1")).toEqual({ kind: "saved" });
  expect(sent.map((call) => `${call.method} ${call.path}`)).toEqual(["GET /api/v1/remotes", "POST /api/v1/remotes", "PATCH /api/v1/remotes/rm_1", "DELETE /api/v1/remotes/rm_1"]);
  handlers["GET /api/v1/remotes"] = () => new Response(null, { status: 204 });
  expect(await readRemotes()).toEqual([]);
  handlers["POST /api/v1/remotes"] = () => replyProblem(422, "remote.invalid", { field: "host" });
  expect(await createRemote(input)).toEqual({ kind: "failed", code: "remote.invalid", values: { field: "host" } });
});

test("a credential goes to /credentials and only its id comes back", async () => {
  handlers["POST /api/v1/credentials"] = () => replyJson({ id: "cr_1", site: "ftp.vnu.edu.vn", user: "an", method: "auto" }, 201);
  expect(await createCredential("ftp.vnu.edu.vn", "an", "s3cret")).toEqual({ id: "cr_1" });
  expect(sent[0]?.body).toEqual({ site: "ftp.vnu.edu.vn", user: "an", password: "s3cret", method: "auto" });
  handlers["POST /api/v1/credentials"] = () => new Response(null, { status: 204 });
  expect(await createCredential("h", "u", "p")).toEqual({ code: "answer.empty", values: {} });
  handlers["POST /api/v1/credentials"] = () => replyProblem(422, "credential.invalid");
  expect(await createCredential("h", "u", "p")).toEqual({ code: "credential.invalid", values: {} });
  handlers["POST /api/v1/credentials"] = () => Promise.reject(new TypeError("down"));
  expect(await createCredential("h", "u", "p")).toEqual({ code: "engine.unreachable", values: {} });
});

test("a folder is read page by page with the cursor of the engine", async () => {
  handlers["GET /api/v1/remotes"] = () => replyJson([remote]);
  handlers["GET /api/v1/remotes/rm_1/entries"] = (request) =>
    new URL(request.url).searchParams.get("cursor") === "c2" ? replyJson({ items: [file("pub/linux/b")], next: null }) : replyJson({ items: [file("pub/linux/a")], next: "c2" });
  render(<Probe id="rm_1" path="pub/linux" />);
  await waitFor(() => expect(out()).toBe("ready:a:c2:false"));
  expect(screen.getByText("ready:rm_1", { exact: false })).toBeTruthy();
  expect(sent.find((call) => call.path.endsWith("/entries"))?.query).toBe("?path=pub%2Flinux");
  act(() => screen.getByText("act").click());
  await waitFor(() => expect(out()).toBe("ready:a,b:null:false"));
  expect(sent.at(-1)?.query).toBe("?path=pub%2Flinux&cursor=c2");
  act(() => screen.getByText("act").click());
  expect(sent.length).toBe(3);
});

test("asking for more twice at once reads one page, and a failed page shows its code", async () => {
  let release: () => void = () => undefined;
  handlers["GET /api/v1/remotes/rm_1/entries"] = (request) => {
    if (new URL(request.url).searchParams.get("cursor") === null) return replyJson({ items: [file("a")], next: "c2" });
    return new Promise((done) => { release = () => done(replyProblem(502, "source.unreachable")); });
  };
  render(<Probe id="rm_1" path="" />);
  await waitFor(() => expect(out()).toBe("ready:a:c2:false"));
  act(() => screen.getByText("twice").click());
  await waitFor(() => expect(out()).toBe("ready:a:c2:true"));
  expect(sent.filter((call) => call.query.includes("cursor")).length).toBe(1);
  act(() => screen.getByText("act").click());
  expect(sent.filter((call) => call.query.includes("cursor")).length).toBe(1);
  act(() => release());
  await waitFor(() => expect(out()).toBe("failed:source.unreachable"));
});

test("a failed page can be read again; a non-problem failure is an unreachable engine", async () => {
  handlers["GET /api/v1/remotes/rm_1/entries"] = () => replyProblem(403, "remote.denied");
  render(<Probe id="rm_1" path="x" />);
  await waitFor(() => expect(out()).toBe("failed:remote.denied"));
  handlers["GET /api/v1/remotes/rm_1/entries"] = () => replyJson({ items: [], next: null });
  act(() => screen.getByText("act").click());
  await waitFor(() => expect(out()).toBe("ready::null:false"));
  handlers["GET /api/v1/remotes/rm_1/entries"] = () => new Response(null, { status: 204 });
  cleanup();
  render(<Probe id="rm_1" path="y" />);
  await waitFor(() => expect(out()).toBe("ready::null:false"));
  cleanup();
  handlers["GET /api/v1/remotes/rm_1/entries"] = () => Promise.reject(new TypeError("down"));
  render(<Probe id="rm_1" path="z" />);
  await waitFor(() => expect(out()).toBe("failed:engine.unreachable"));
});

test("a page that arrives after the folder changed is dropped, and nothing is read while offline", async () => {
  let late: () => void = () => undefined;
  handlers["GET /api/v1/remotes/rm_1/entries"] = (request) => {
    if (new URL(request.url).searchParams.get("path") === "old") return new Promise((done) => { late = () => done(replyJson({ items: [file("old/x")], next: "c" })); });
    return replyJson({ items: [file("new/y")], next: null });
  };
  const view = render(<Probe id="rm_1" path="old" />);
  view.rerender(<Probe id="rm_1" path="new" />);
  await waitFor(() => expect(out()).toBe("ready:y:null:false"));
  act(() => late());
  expect(out()).toBe("ready:y:null:false");
  cleanup();
  store.setConnection("offline");
  sent = [];
  render(<Probe id="rm_1" path="new" />);
  expect(out()).toBe("loading");
  expect(sent).toEqual([]);
});

test("a second page that arrives after the folder changed is dropped too", async () => {
  let release: () => void = () => undefined;
  handlers["GET /api/v1/remotes/rm_1/entries"] = (request) => {
    const url = new URL(request.url);
    if (url.searchParams.get("cursor") !== null) return new Promise((done) => { release = () => done(replyJson({ items: [file("late")], next: null })); });
    return replyJson({ items: [file(url.searchParams.get("path") ?? "")], next: url.searchParams.get("path") === "a" ? "c" : null });
  };
  const view = render(<Probe id="rm_1" path="a" />);
  await waitFor(() => expect(out()).toBe("ready:a:c:false"));
  act(() => screen.getByText("act").click());
  view.rerender(<Probe id="rm_1" path="b" />);
  await waitFor(() => expect(out()).toBe("ready:b:null:false"));
  act(() => release());
  expect(out()).toBe("ready:b:null:false");
});

test("a failed second page that arrives after the folder changed is dropped", async () => {
  let release: () => void = () => undefined;
  handlers["GET /api/v1/remotes/rm_1/entries"] = (request) => {
    const url = new URL(request.url);
    if (url.searchParams.get("cursor") !== null) return new Promise((done) => { release = () => done(replyProblem(502, "source.unreachable")); });
    return replyJson({ items: [file(url.searchParams.get("path") ?? "")], next: url.searchParams.get("path") === "a" ? "c" : null });
  };
  const view = render(<Probe id="rm_1" path="a" />);
  await waitFor(() => expect(out()).toBe("ready:a:c:false"));
  act(() => screen.getByText("act").click());
  view.rerender(<Probe id="rm_1" path="b" />);
  await waitFor(() => expect(out()).toBe("ready:b:null:false"));
  act(() => release());
  expect(out()).toBe("ready:b:null:false");
});

test("readTree gives every file below a folder, across pages and subfolders", async () => {
  const tree: Record<string, { items: RemoteEntry[]; next: string | null }> = {
    "pub/linux": { items: [dir("pub/linux/iso"), file("pub/linux/README")], next: "p2" },
    "pub/linux#p2": { items: [dir("pub/linux/tools")], next: null },
    "pub/linux/iso": { items: [file("pub/linux/iso/a.iso")], next: null },
    "pub/linux/tools": { items: [], next: null },
  };
  handlers["GET /api/v1/remotes/rm_1/entries"] = (request) => {
    const url = new URL(request.url);
    const cursor = url.searchParams.get("cursor");
    return replyJson(tree[`${url.searchParams.get("path")}${cursor === null ? "" : `#${cursor}`}`]);
  };
  const result = await readTree("rm_1", "pub/linux");
  expect(result.kind === "listed" && result.files.map((entry) => entry.path).sort()).toEqual(["pub/linux/README", "pub/linux/iso/a.iso"]);
});

test("readTree reports the code of a refusal", async () => {
  handlers["GET /api/v1/remotes/rm_1/entries"] = () => replyProblem(409, "sftp.host_key", { fingerprint: "SHA256:x", kind: "ed25519", previous: "SHA256:y" });
  expect(await readTree("rm_1", "a")).toEqual({ kind: "failed", code: "sftp.host_key", values: { fingerprint: "SHA256:x", kind: "ed25519", previous: "SHA256:y" } });
});

test("addLinks sends one add operation with every link", async () => {
  handlers["POST /api/v1/operations"] = () => replyJson({ id: "op_1", state: "running", total: 2, results: [], undo_until: null }, 202);
  const links = [{ url: "ftp://h:21/a" }, { url: "ftp://h:21/b" }];
  expect(await addLinks(links)).toEqual({ kind: "added", total: 2 });
  expect(sent[0]?.body).toEqual({ action: "add", links });
  handlers["POST /api/v1/operations"] = () => replyProblem(422, "operation.invalid");
  expect(await addLinks(links)).toEqual({ kind: "failed", code: "operation.invalid", values: {} });
});

test("trustHostKey sends POST /remotes/{id}/host-keys with replace for changed keys and reports failures", async () => {
  handlers["POST /api/v1/remotes/rm_1/host-keys"] = () => new Response(null, { status: 204 });
  expect(await trustHostKey("rm_1", { fingerprint: "SHA256:new", replace: true })).toEqual({ kind: "saved" });
  expect(await trustHostKey("rm_1", { fingerprint: "SHA256:first" })).toEqual({ kind: "saved" });
  expect(sent).toEqual([
    { method: "POST", path: "/api/v1/remotes/rm_1/host-keys", query: "", body: { fingerprint: "SHA256:new", replace: true } },
    { method: "POST", path: "/api/v1/remotes/rm_1/host-keys", query: "", body: { fingerprint: "SHA256:first" } },
  ]);
  handlers["POST /api/v1/remotes/rm_1/host-keys"] = () => replyProblem(409, "sftp.host_key", { fingerprint: "SHA256:other", kind: "ed25519", previous: "SHA256:old" });
  expect(await trustHostKey("rm_1", { fingerprint: "SHA256:new", replace: true })).toEqual({
    kind: "failed",
    code: "sftp.host_key",
    values: { fingerprint: "SHA256:other", kind: "ed25519", previous: "SHA256:old" },
  });
  handlers["POST /api/v1/remotes/rm_1/host-keys"] = () => replyProblem(403, "access.denied");
  expect(await trustHostKey("rm_1", { fingerprint: "SHA256:new", replace: true })).toEqual({ kind: "failed", code: "access.denied" });
  handlers["POST /api/v1/remotes/rm_1/host-keys"] = () => Promise.reject(new TypeError("down"));
  expect(await trustHostKey("rm_1", { fingerprint: "SHA256:new", replace: true })).toEqual({ kind: "failed", code: "engine.unreachable" });
});
