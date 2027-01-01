import { expect, test } from "vitest";
import { NO_MORE, addPath, curlFailure, isAccepted, isCurl, isLink, kindOf, pickQueue, pickRoot, qualityStep, sizeText, stepOf, toDraft } from "../views/add/add-model.ts";
import { probe } from "../data/testkit.ts";

const make = (extra: Record<string, unknown> = {}) => probe(extra) as never;

test("only web, FTP and magnet links start a check", () => {
  expect(["https://a.test/x", " HTTP://a", "ftp://a", "sftp://a", "magnet:?xt=1"].map(isLink)).toEqual([true, true, true, true, true]);
  expect(["", "curl 'https://a'", "a.test/x"].map(isLink)).toEqual([false, false, false]);
});

test("the kind of a file comes from its type, then from its name", () => {
  const kinds = [
    ["video/mp4", "a.mp4"],
    ["audio/mpeg", "a.mp3"],
    ["image/png", "a.png"],
    ["text/plain", "a.txt"],
    ["application/pdf", "a.pdf"],
    [null, "a.tar.gz"],
    [null, "a.MSI"],
    [null, "a.bin"],
  ] as const;
  expect(kinds.map(([type, name]) => kindOf(make({ content_type: type, name })))).toEqual([
    "video",
    "audio",
    "image",
    "document",
    "document",
    "archive",
    "program",
    "other",
  ]);
});

test("the next step follows the kind, and a duplicate comes first", () => {
  expect(["file", "page", "media", "torrent"].map((kind) => stepOf(make({ kind })))).toEqual(["none", "pick", "quality", "torrent"]);
  expect(stepOf(make({ duplicate_of: "dl_1" }))).toBe("duplicate");
  expect(stepOf(make({ exists: true, kind: "page" }))).toBe("duplicate");
});

test("sizes use 1000 and the number format of the language", () => {
  expect(sizeText(512, "vi")).toBe("512 B");
  expect(sizeText(378_000_000, "vi")).toBe("378 MB");
  expect(sizeText(5_900_000_000, "vi")).toBe("5,9 GB");
  expect(sizeText(1_800_000_000_000, "en")).toBe("1.8 TB");
  expect(sizeText(5_000_000_000_000_000, "en")).toBe("5,000 TB");
});

test("a chosen folder and queue win, then the default, then the first, then nothing", () => {
  const roots = [{ id: "a", default: false }, { id: "b", default: true }] as never;
  expect([pickRoot(roots, "a"), pickRoot(roots, "zz"), pickRoot(roots, "")]).toEqual(["a", "b", "b"]);
  expect(pickRoot([{ id: "a", default: false }] as never, "")).toBe("a");
  expect(pickRoot([], "a")).toBe("");
  const queues = [{ id: "q1" }, { id: "q2" }] as never;
  expect([pickQueue(queues, "q2"), pickQueue(queues, "zz"), pickQueue([], "")]).toEqual(["q2", "q1", ""]);
});

test("the draft carries the draft id, the state, the plan, the folder and only the extras that were set", () => {
  const base = { link: " https://a.test/f ", probe: make(), root: "r1", queue: "q1", more: NO_MORE, later: false };
  expect(toDraft(base)).toEqual({
    url: "https://a.test/f",
    draft: "dr_1",
    desired_state: "running",
    plan: { connections: null, bytes_per_sec: null, queue: "q1", priority: 0 },
    target: { root: "r1", folder: "", name: null },
  });
  const set = toDraft({
    ...base,
    root: "",
    queue: "",
    later: true,
    more: { name: " mine.iso ", tags: [], connections: 4, lane: "ln1", checksum: " abc ", inOrder: true },
  });
  expect(set).toMatchObject({
    desired_state: "paused",
    plan: { connections: 4, queue: null },
    extras: { lane: "ln1", checksum: { algorithm: "sha256", value: "abc" }, in_order: true, proxy: null, when_done: "nothing" },
  });
  expect(set.target).toBeUndefined();
  const named = toDraft({ ...base, more: { ...NO_MORE, name: "mine.iso" } });
  expect(named.target).toEqual({ root: "r1", folder: "", name: "mine.iso" });
  expect(toDraft({ ...base, more: { ...NO_MORE, name: "file.iso" } }).target?.name).toBeNull();
  expect(toDraft({ ...base, more: { ...NO_MORE, inOrder: true } }).extras).toMatchObject({ lane: null, checksum: null });
});

test("qualityStep adds one quality as it is and asks for any other count", () => {
  const item = (kind: "media" | "file", height: number) => ({ kind, height, link: "l", name: "n" }) as never;
  const of = (items: unknown[]) => ({ id: "r", state: "done", title: null, page_url: null, items, failure: null }) as never;
  expect(qualityStep(of([item("media", 720)]))).toBe("add");
  expect(qualityStep(of([item("media", 720), item("file", 0)]))).toBe("add");
  expect(qualityStep(of([item("media", 720), item("media", 1080), item("media", 480)]))).toBe("ask");
  expect(qualityStep(of([item("file", 0)]))).toBe("ask");
  expect(qualityStep(of([]))).toBe("ask");
});

test("isCurl detects text starting with curl or curl.exe as a word, and isAccepted allows links or cURL", () => {
  expect(
    ["curl 'https://a.test/x'", "  CURL https://a.test/x", 'curl.exe "https://a.test/x"', "curl\nhttps://a.test/x", "curl"].map(isCurl),
  ).toEqual([true, true, true, true, true]);
  expect(["", "https://a.test/x", "https://curl.se/x", "curly https://a.test/x", "curl-foo https://a.test/x", "hello"].map(isCurl)).toEqual([
    false,
    false,
    false,
    false,
    false,
    false,
  ]);
  expect(["https://a.test/x", "curl 'https://a.test/x'", "curly"].map(isAccepted)).toEqual([true, true, false]);
});

test("addPath omits the query string for cURL commands so headers never enter the URL", () => {
  expect(addPath("", "https://a.test/x")).toBe("/downloads");
  expect(addPath("many", " https://a.test/x ")).toBe("/downloads/add/many?link=https%3A%2F%2Fa.test%2Fx");
  expect(addPath("many", "curl 'https://a.test/x' -H 'Authorization: Bearer s'")).toBe("/downloads/add/many");
});

test("toDraft sends curl instead of url without a probe draft for pasted cURL commands", () => {
  const command = "curl 'https://a.test/f' -H 'Cookie: sid=1'";
  const draft = toDraft({ link: `  ${command}  `, root: "r1", queue: "q1", more: NO_MORE, later: false });
  expect(draft).toEqual({
    curl: command,
    desired_state: "running",
    plan: { connections: null, bytes_per_sec: null, queue: "q1", priority: 0 },
    target: { root: "r1", folder: "", name: null },
  });
  expect(draft.url).toBeUndefined();
  expect(draft.draft).toBeUndefined();
  const named = toDraft({ link: command, root: "r1", queue: "", more: { ...NO_MORE, name: "saved.bin" }, later: true });
  expect(named.target).toEqual({ root: "r1", folder: "", name: "saved.bin" });
  expect(named.desired_state).toBe("paused");
});

test("curlFailure maps curl error codes and includes the option name for curl.invalid when present", () => {
  expect(curlFailure("file.exists")).toBeUndefined();
  expect(curlFailure("curl.invalid", { option: "--ftp-ssl" })).toEqual({
    title: "error.curl.invalid.title",
    text: "add.curl_invalid_option",
    values: { option: "--ftp-ssl" },
  });
  expect(curlFailure("curl.invalid")).toEqual({
    title: "error.curl.invalid.title",
    text: "error.curl.invalid.text",
    values: {},
  });
  expect(curlFailure("curl.invalid", {})).toEqual({
    title: "error.curl.invalid.title",
    text: "error.curl.invalid.text",
    values: {},
  });
  expect(curlFailure("curl.invalid", { option: "" })).toEqual({
    title: "error.curl.invalid.title",
    text: "error.curl.invalid.text",
    values: { option: "" },
  });
  expect(curlFailure("curl.file_refused")).toEqual({
    title: "error.curl.file_refused.title",
    text: "error.curl.file_refused.text",
    values: {},
  });
  expect(curlFailure("curl.needs_consent")).toEqual({
    title: "error.curl.needs_consent.title",
    text: "error.curl.needs_consent.text",
    values: {},
  });
});

test("toDraft includes insecure_tls_consent only when consented for a cURL command", () => {
  const command = "curl -k 'https://a.test/f'";
  const withoutConsent = toDraft({ link: command, root: "r1", queue: "q1", more: NO_MORE, later: false });
  expect(withoutConsent.insecure_tls_consent).toBeUndefined();

  const withConsent = toDraft({
    link: command,
    root: "r1",
    queue: "q1",
    more: NO_MORE,
    later: false,
    insecureTlsConsent: true,
  });
  expect(withConsent).toMatchObject({ curl: command, insecure_tls_consent: true });
  expect(withConsent.url).toBeUndefined();

  const plainUrl = toDraft({
    link: "https://a.test/f",
    probe: make(),
    root: "r1",
    queue: "q1",
    more: NO_MORE,
    later: false,
    insecureTlsConsent: true,
  });
  expect(plainUrl.insecure_tls_consent).toBeUndefined();
});
