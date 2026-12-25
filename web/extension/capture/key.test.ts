import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import { captureKey } from "./key.ts";

const sha = (parts: (string | Uint8Array)[]): string => {
  const hash = createHash("sha256");
  for (const part of parts) hash.update(part);
  return hash.digest("hex");
};

describe("captureKey", () => {
  it("is the SHA-256 in hex of method, link and body", async () => {
    const body = new Uint8Array([1, 2, 255]);
    expect(await captureKey("POST", "https://a.test/f", body)).toBe(sha(["POST\nhttps://a.test/f\n", body]));
  });

  it("is the SHA-256 of the head alone without a body", async () => {
    const key = await captureKey("GET", "https://a.test/f", null);
    expect(key).toBe(sha(["GET\nhttps://a.test/f\n"]));
    expect(key).toMatch(/^[0-9a-f]{64}$/);
  });

  it("is the same for the same click and another for another one", async () => {
    const one = await captureKey("GET", "https://a.test/f", null);
    expect(await captureKey("GET", "https://a.test/f", null)).toBe(one);
    expect(await captureKey("GET", "https://a.test/g", null)).not.toBe(one);
    expect(await captureKey("POST", "https://a.test/f", null)).not.toBe(one);
    expect(await captureKey("GET", "https://a.test/f", new Uint8Array([0]))).not.toBe(one);
  });
});
