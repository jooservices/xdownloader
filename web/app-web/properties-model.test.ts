import { expect, test } from "vitest";
import type { Download } from "@xdownloader/data";
import {
  headersText,
  localTime,
  parseHeaders,
  parseProxy,
  proxyText,
  toChange,
  toForm,
  type Form,
} from "../views/detail/properties-model.ts";

export function full(extra: Partial<Download> = {}): Download {
  return {
    id: "a",
    revision: 4,
    url: "https://x.test/f.iso",
    note: "",
    plan: { connections: null, bytes_per_sec: null, queue: "q1", priority: 0 },
    extras: {
      lane: null,
      proxy: null,
      credential: null,
      headers: [],
      checksum: null,
      in_order: false,
      browser_like: false,
      start_at: null,
      stop_queue_after: false,
      node: null,
      when_done: "nothing",
    },
    ...extra,
  } as Download;
}

const built = (now: Form, d: Download) => toChange(now, toForm(d), d);

test("a form of a plain download shows automatic values", () => {
  expect(toForm(full())).toEqual({
    url: "https://x.test/f.iso",
    connections: 0,
    priority: "0",
    limit: 100,
    lane: "",
    proxy: "",
    credential: "",
    headers: "",
    checksum: "",
    stopQueue: false,
    whenDone: "nothing",
    startAt: "",
    note: "",
  });
});

test("a limit shows in MB/s, at least 1 and at most 100", () => {
  const limit = (bytes: number) => toForm(full({ plan: { ...full().plan, bytes_per_sec: bytes } })).limit;
  expect(limit(25_000_000)).toBe(25);
  expect(limit(100)).toBe(1);
  expect(limit(900_000_000)).toBe(100);
});

test("nothing touched sends the plan and extras as they are", () => {
  const d = full({ plan: { connections: 3, bytes_per_sec: 123, queue: "q1", priority: 1 } });
  expect(built(toForm(d), d)).toEqual({ change: { plan: d.plan, extras: d.extras } });
});

test("connections 0 is null; priority and limit are written; infinity is null", () => {
  const d = full({ plan: { connections: 3, bytes_per_sec: 5_000_000, queue: null, priority: 0 } });
  const was = toForm(d);
  expect(toChange({ ...was, connections: 0, priority: "-1", limit: 100 }, was, d)).toEqual({
    change: { plan: { connections: null, bytes_per_sec: null, queue: null, priority: -1 }, extras: d.extras },
  });
  expect(toChange({ ...was, connections: 8, limit: 20 }, was, d)).toEqual({
    change: { plan: { connections: 8, bytes_per_sec: 20_000_000, queue: null, priority: 0 }, extras: d.extras },
  });
});

test("url and note go only when they changed", () => {
  const d = full();
  const was = toForm(d);
  expect(toChange({ ...was, url: "https://y.test/", note: "n" }, was, d)).toEqual({
    change: { plan: d.plan, extras: d.extras, url: "https://y.test/", note: "n" },
  });
});

test("network and after fields are written into extras", () => {
  const d = full();
  const was = toForm(d);
  const now: Form = {
    ...was,
    lane: "l1",
    proxy: "socks5://p.test:1080",
    credential: "c1",
    headers: "Referer: https://a.test/\nCookie: a=b",
    checksum: " ABC123 ",
    stopQueue: true,
    whenDone: "sleep",
    startAt: "2027-01-02T03:04",
  };
  const result = toChange(now, was, d);
  expect(result).toEqual({
    change: {
      plan: d.plan,
      extras: {
        ...d.extras,
        lane: "l1",
        proxy: { type: "socks5", host: "p.test", port: 1080, bypass: [] },
        credential: "c1",
        headers: [
          { name: "Referer", value: "https://a.test/" },
          { name: "Cookie", value: "a=b" },
        ],
        checksum: { algorithm: "sha256", value: "abc123" },
        stop_queue_after: true,
        when_done: "sleep",
        start_at: new Date("2027-01-02T03:04").toISOString(),
      },
    },
  });
  const again = toForm({ ...d, extras: (result as { change: { extras: Download["extras"] } }).change.extras });
  expect(again.startAt).toBe("2027-01-02T03:04");
});

test("emptied fields become the automatic value", () => {
  const d = full();
  const filled = {
    ...d,
    extras: {
      ...d.extras,
      lane: "l1",
      credential: "c1",
      checksum: { algorithm: "md5" as const, value: "x" },
      start_at: "2027-01-02T03:04:00.000Z",
      proxy: { type: "http" as const, host: "h", bypass: ["a"] },
      headers: [{ name: "A", value: "b" }],
    },
  };
  const was = toForm(filled);
  expect(was.proxy).toBe("http://h");
  const now = { ...was, lane: "", credential: "", checksum: "", startAt: "", proxy: "", headers: "" };
  const result = toChange(now, was, filled) as { change: { extras: Download["extras"] } };
  expect(result.change.extras).toMatchObject({
    lane: null,
    credential: null,
    checksum: null,
    start_at: null,
    proxy: null,
    headers: [],
  });
});

test("a field that cannot be read stops the save and names the fault", () => {
  const d = full();
  const was = toForm(d);
  expect(toChange({ ...was, proxy: "ftp://a" }, was, d)).toEqual({ bad: "properties.proxy_bad" });
  expect(toChange({ ...was, headers: "no colon" }, was, d)).toEqual({ bad: "properties.headers_bad" });
  expect(toChange({ ...was, startAt: "tomorrow" }, was, d)).toEqual({ bad: "properties.start_bad" });
});

test("proxy text goes both ways", () => {
  expect(proxyText(null)).toBe("");
  expect(proxyText({ type: "system", bypass: [] })).toBe("system");
  expect(proxyText({ type: "pac", pac_url: "https://p/x.pac", bypass: [] })).toBe("https://p/x.pac");
  expect(proxyText({ type: "pac", bypass: [] })).toBe("pac");
  expect(proxyText({ type: "http", host: "h", port: 80, bypass: [] })).toBe("http://h:80");
  expect(parseProxy("", null)).toBeNull();
  expect(parseProxy("system", { type: "http", host: "h", bypass: ["z"] })).toEqual({ type: "system", bypass: ["z"] });
  expect(parseProxy("https://h", null)).toEqual({ type: "https", host: "h", bypass: [] });
  expect(parseProxy("socks4://h:9", null)).toEqual({ type: "socks4", host: "h", port: 9, bypass: [] });
  expect(parseProxy("pac://h", null)).toBeUndefined();
  expect(parseProxy("nonsense", null)).toBeUndefined();
});

test("header text goes both ways", () => {
  expect(headersText([{ name: "A", value: "b: c" }])).toBe("A: b: c");
  expect(parseHeaders("A: b: c\n\n B :d ")).toEqual([
    { name: "A", value: "b: c" },
    { name: "B", value: "d" },
  ]);
  expect(parseHeaders("")).toEqual([]);
  expect(parseHeaders(": x")).toBeUndefined();
  expect(parseHeaders("two words: x")).toBeUndefined();
  expect(parseHeaders("nocolon")).toBeUndefined();
});

test("no start time is an empty field", () => {
  expect(localTime(null)).toBe("");
});
