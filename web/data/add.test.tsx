import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { UNREACHABLE, WAIT_MS, useAdd, useOpenExisting, useProbe, useQueues, useRoots, type Added } from "./add.ts";
import { probe, replyJson, replyProblem, startEngine } from "./testkit.ts";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function Probing(p: { link: string }) {
  const got = useProbe(p.link);
  return <p data-testid="p">{got.state === "ready" ? `ready:${got.probe.name}` : got.state === "failed" ? `failed:${got.code}` : got.state}</p>;
}

const shown = () => screen.getByTestId("p").textContent;
const settle = (ms = WAIT_MS) => act(() => vi.advanceTimersByTimeAsync(ms));

test("an empty link is idle and asks nothing", async () => {
  const engine = startEngine();
  const view = render(<Probing link="" />);
  await settle(2000);
  expect(shown()).toBe("idle");
  expect(engine.probes).toHaveLength(0);
  view.unmount();
});

test("the probe waits 400 ms after the last key and asks once", async () => {
  const engine = startEngine();
  engine.probing(() => replyJson(probe({ name: "a.iso" })));
  const view = render(<Probing link="https://x.test/a" />);
  expect(shown()).toBe("loading");
  await settle(WAIT_MS - 1);
  expect(engine.probes).toHaveLength(0);
  await settle(1);
  expect(shown()).toBe("ready:a.iso");
  expect(engine.probes).toEqual([{ url: "https://x.test/a" }]);
  view.rerender(<Probing link="" />);
  expect(shown()).toBe("idle");
});

test("typing again restarts the wait", async () => {
  const engine = startEngine();
  const view = render(<Probing link="https://x.test/a" />);
  await settle(300);
  view.rerender(<Probing link="https://x.test/ab" />);
  await settle(300);
  expect(engine.probes).toHaveLength(0);
  await settle(100);
  expect(engine.probes).toEqual([{ url: "https://x.test/ab" }]);
});

test("AC3 an older answer that comes late is ignored", async () => {
  const engine = startEngine();
  let late: (r: Response) => void = () => undefined;
  engine.probing((body) =>
    body.url === "https://x.test/a"
      ? new Promise<Response>((resolve) => void (late = resolve))
      : replyJson(probe({ name: "b.iso" })),
  );
  const view = render(<Probing link="https://x.test/a" />);
  await settle();
  view.rerender(<Probing link="https://x.test/b" />);
  await settle();
  expect(shown()).toBe("ready:b.iso");
  await act(async () => late(replyJson(probe({ name: "a.iso" }))));
  expect(shown()).toBe("ready:b.iso");
});

test("a problem of the engine gives its code and a lost engine gives engine.unreachable", async () => {
  const engine = startEngine();
  engine.probing(() => replyProblem(422, "link.invalid"));
  const view = render(<Probing link="https://x.test/a" />);
  await settle();
  expect(shown()).toBe("failed:link.invalid");
  engine.probing(() => {
    throw new TypeError("down");
  });
  view.rerender(<Probing link="https://x.test/b" />);
  await settle();
  expect(shown()).toBe(`failed:${UNREACHABLE}`);
});

test("an answer without a body is a failure", async () => {
  const engine = startEngine();
  engine.probing(() => new Response(null, { status: 204 }));
  render(<Probing link="https://x.test/a" />);
  await settle();
  expect(shown()).toBe("failed:answer.empty");
});

function Adder(p: { tags?: string[]; into: { current: Added | undefined } }) {
  const add = useAdd();
  return <button onClick={() => void add({ url: "https://x.test/f" }, "key-1", p.tags).then((r) => (p.into.current = r))}>go</button>;
}

async function press() {
  await act(async () => screen.getByRole("button").click());
  await act(() => vi.advanceTimersByTimeAsync(10));
}

test("a new download is sent with the key of the dialog and answered", async () => {
  const engine = startEngine();
  const into: { current: Added | undefined } = { current: undefined };
  render(<Adder into={into} />);
  await press();
  expect(engine.created).toEqual([{ key: "key-1", body: { url: "https://x.test/f" } }]);
  expect(into.current).toMatchObject({ kind: "added", download: { id: "new" } });
  expect(engine.patches).toHaveLength(0);
});

test("tags follow in one PATCH with the revision, and a lost tag does not undo the download", async () => {
  const engine = startEngine();
  engine.downloads.set("new", { id: "new", revision: 1, name: "n", state: "queued" } as never);
  const into: { current: Added | undefined } = { current: undefined };
  render(<Adder into={into} tags={["3D"]} />);
  await press();
  expect(engine.patches).toEqual([{ id: "new", ifMatch: '"1"', body: { tags: ["3D"] } }]);
  engine.patchAnswers.push("down");
  await press();
  expect(into.current?.kind).toBe("added");
});

test("a refusal gives its code, a lost engine gives engine.unreachable, an empty answer is a failure", async () => {
  const engine = startEngine();
  const into: { current: Added | undefined } = { current: undefined };
  render(<Adder into={into} />);
  engine.creating(() => replyProblem(409, "file.exists"));
  await press();
  expect(into.current).toEqual({ kind: "failed", code: "file.exists" });
  engine.creating(() => {
    throw new TypeError("down");
  });
  await press();
  expect(into.current).toEqual({ kind: "failed", code: UNREACHABLE });
  engine.creating(() => new Response(null, { status: 204 }));
  await press();
  expect(into.current).toEqual({ kind: "failed", code: "answer.empty" });
});

function CurlAdder(p: { curl: string; into: { current: Added | undefined } }) {
  const add = useAdd();
  return <button onClick={() => void add({ curl: p.curl }, "key-curl").then((r) => (p.into.current = r))}>go</button>;
}

test("a cURL draft posts curl without url and keeps problem detail values on refusal", async () => {
  const engine = startEngine();
  const into: { current: Added | undefined } = { current: undefined };
  const command = "curl 'https://x.test/f' -H 'Authorization: Bearer secret'";
  render(<CurlAdder curl={command} into={into} />);
  await press();
  expect(engine.created).toEqual([{ key: "key-curl", body: { curl: command } }]);
  expect(into.current).toMatchObject({ kind: "added", download: { id: "new" } });
  engine.creating(() => replyProblem(422, "curl.invalid", { option: "--ftp-ssl" }));
  await press();
  expect(into.current).toEqual({ kind: "failed", code: "curl.invalid", values: { option: "--ftp-ssl" } });
  engine.creating(() => replyProblem(422, "curl.needs_consent"));
  await press();
  expect(into.current).toEqual({ kind: "failed", code: "curl.needs_consent" });
  engine.creating(() => replyProblem(422, "curl.file_refused"));
  await press();
  expect(into.current).toEqual({ kind: "failed", code: "curl.file_refused" });
});

function Lists() {
  return (
    <p>
      {useRoots().map((r) => r.path)}|{useQueues().map((q) => q.name)}
    </p>
  );
}

test("roots and queues are read from the engine", async () => {
  const engine = startEngine();
  engine.lists.roots = [{ id: "r1", path: "/volume1" }];
  engine.lists.queues = [{ id: "q1", name: "Main" }];
  render(<Lists />);
  await act(() => vi.advanceTimersByTimeAsync(10));
  expect(screen.getByText("/volume1|Main")).toBeTruthy();
});

function Opener(p: { id: string; seen: unknown[] }) {
  const open = useOpenExisting();
  return <button onClick={() => void open(p.id).then((r) => p.seen.push(r))}>open</button>;
}

test("the existing file is read from /content and opened in a new tab; a failure gives its code", async () => {
  const engine = startEngine();
  const opened = vi.fn();
  vi.stubGlobal("open", opened);
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:x" }));
  const seen: unknown[] = [];
  render(<Opener id="d1" seen={seen} />);
  await act(async () => screen.getByText("open").click());
  await vi.waitFor(() => expect(seen).toHaveLength(1));
  expect(seen[0]).toEqual({ kind: "opened" });
  expect(engine.contents).toEqual(["d1"]);
  expect(opened).toHaveBeenCalledWith("blob:x", "_blank", "noopener");
  engine.contentAnswers.push(404, "down");
  await act(async () => screen.getByText("open").click());
  await act(async () => screen.getByText("open").click());
  await vi.waitFor(() => expect(seen).toHaveLength(3));
  expect(seen.slice(1)).toEqual([
    { kind: "failed", code: "test.404" },
    { kind: "failed", code: UNREACHABLE },
  ]);
  expect(engine.created).toHaveLength(0);
});
