import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { capturePolicyTarget, readMissedCaptures } from "./capture-policy.ts";
import { replyJson, stubRequest } from "./testkit.ts";

stubRequest();

const POLICY = {
  enabled: true,
  types: ["zip"],
  min_bytes: 512_000,
  skip_sites: [],
  hidden_button_sites: [],
  bypass_key: "alt",
  private_windows: false,
  take_inline: true,
  clipboard: false,
  update_rules: true,
  site_rules: [],
  revision: 7,
};
let response: Response;
let requests: Request[];

beforeEach(() => {
  requests = [];
  response = replyJson(POLICY);
  vi.stubGlobal("fetch", async (request: Request) => {
    requests.push(request);
    return response.clone();
  });
});

afterEach(() => vi.unstubAllGlobals());

describe("capture policy API target", () => {
  test("reads the policy and its ETag", async () => {
    response.headers.set("ETag", '"7"');
    await expect(capturePolicyTarget.read()).resolves.toEqual({ value: POLICY, etag: '"7"' });
    expect(requests[0]?.method).toBe("GET");
    expect(new URL(requests[0]?.url ?? "").pathname).toBe("/api/v1/capture-policy");
  });

  test("a missing response body or ETag produces an empty target", async () => {
    response = new Response(null, { status: 204 });
    await expect(capturePolicyTarget.read()).resolves.toBeUndefined();
    response = replyJson(POLICY);
    await expect(capturePolicyTarget.read()).resolves.toMatchObject({ etag: "" });
  });

  test("patches only the supplied fields with a quoted If-Match revision", async () => {
    response = replyJson(POLICY);
    await capturePolicyTarget.write("7", { enabled: false });
    expect(requests[0]?.method).toBe("PATCH");
    expect(requests[0]?.headers.get("If-Match")).toBe('"7"');
    expect(await requests[0]?.json()).toEqual({ enabled: false });
  });

  test("a non-problem error response is refused", async () => {
    response = new Response("failed", { status: 500 });
    await expect(capturePolicyTarget.write('"7"', { clipboard: true })).rejects.toThrow("engine answered 500");
  });
});

test("reads the recent missed-link list and returns an empty list when the reply is empty", async () => {
  const misses = [{ at: "2026-12-31T00:00:00Z", link: "https://files.test/a.zip", page: "https://files.test/", name: "a.zip", site: "files.test", reason: "type" }];
  response = replyJson(misses);
  await expect(readMissedCaptures()).resolves.toEqual(misses);
  expect(new URL(requests[0]?.url ?? "").searchParams.get("minutes")).toBe("10");
  response = new Response(null, { status: 204 });
  await expect(readMissedCaptures()).resolves.toEqual([]);
});
