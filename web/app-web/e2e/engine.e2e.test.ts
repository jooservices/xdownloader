import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test } from "@playwright/test";

// The real engine serves the built page (--web-dir) and a fake server of the test kit holds the file.
const ROOT = resolve(import.meta.dirname, "../../..");
const EXE = process.platform === "win32" ? ".exe" : "";
const DIST = resolve(import.meta.dirname, "../dist");
// Routes that other tickets build; the page asks for them and the engine answers 404 until they land.
// Remove a route from this list when its ticket merges: capabilities (XDWL-117), summary and
// preferences (XDWL-481), saved filters (XDWL-215). The engine has no module "core" yet, so its
// settings (the speed limit) answer 404 module.missing; no ticket owns that yet.
const NOT_BUILT_YET = ["/api/v1/capabilities", "/api/v1/modules/core/settings", "/api/v1/summary", "/api/v1/me/preferences", "/api/v1/saved-filters"];

function build(...args: string[]): void {
  const done = spawnSync("cargo", ["build", "--quiet", ...args], { cwd: ROOT, stdio: "inherit" });
  expect(done.status, `cargo build ${args.join(" ")}`).toBe(0);
}

async function freePort(): Promise<number> {
  const server = createServer();
  await new Promise<void>((ok) => server.listen(0, "127.0.0.1", ok));
  const address = server.address();
  await new Promise((ok) => server.close(ok));
  return typeof address === "object" && address !== null ? address.port : 0;
}

async function until<T>(what: string, read: () => Promise<T | undefined> | T | undefined): Promise<T> {
  const end = Date.now() + 60_000;
  while (Date.now() < end) {
    const value = await read();
    if (value !== undefined) {
      return value;
    }
    await new Promise((ok) => setTimeout(ok, 100));
  }
  throw new Error(`timeout: ${what}`);
}

async function firstLine(child: ChildProcess): Promise<string> {
  let text = "";
  child.stdout?.on("data", (chunk: Buffer) => (text += chunk.toString()));
  return until("the fake server address", () => (text.includes("\n") ? text.split("\n")[0]?.trim() : undefined));
}

test.setTimeout(300_000);

test("the page of the real engine has no CSP error and no 404 and lists the download", async ({ browser }) => {
  build("--package", "xdownloader", "--package", "xd-test-kit", "--example", "fake-server");
  const home = mkdtempSync(join(tmpdir(), "xd-home-"));
  const user = mkdtempSync(join(tmpdir(), "xd-user-"));
  const fake = spawn(join(ROOT, "target/debug/examples", `fake-server${EXE}`), ["/a.bin", "5000"], { stdio: ["ignore", "pipe", "inherit"] });
  const port = await freePort();
  const engine = spawn(join(ROOT, "target/debug", `xdownloader${EXE}`), ["--no-browser", "--port", String(port), "--home", home, "--web-dir", DIST], {
    env: { ...process.env, XDOWNLOADER_HOME: home, HOME: user, USERPROFILE: user, XDG_DOWNLOAD_DIR: join(user, "Downloads") },
    stdio: "ignore",
  });
  try {
    const link = `${await firstLine(fake)}/a.bin`;
    const key = await until("engine.key", () => (existsSync(join(home, "engine.json")) ? readFileSync(join(home, "engine.key"), "utf8").trim() : undefined));
    const base = `http://127.0.0.1:${String(port)}`;
    const headers = { authorization: `Bearer ${key}`, "content-type": "application/json" };
    const added = await fetch(`${base}/api/v1/downloads`, { method: "POST", headers, body: JSON.stringify({ url: link }) });
    expect(added.status).toBe(201);
    await until("the download completes", async () => {
      const page = (await (await fetch(`${base}/api/v1/downloads`, { headers })).json()) as { items: { state: string }[] };
      return page.items.some((item) => item.state === "completed") ? true : undefined;
    });

    const context = await browser.newContext({ extraHTTPHeaders: { authorization: `Bearer ${key}` } });
    const page = await context.newPage();
    const errors: string[] = [];
    const missing: string[] = [];
    page.on("console", (message) => message.type() === "error" && errors.push(message.text()));
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("response", (response) => response.status() === 404 && missing.push(new URL(response.url()).pathname));
    await page.goto(`${base}/downloads`);
    await expect(page.getByText("a.bin")).toBeVisible();

    expect(errors.filter((text) => text.includes("Content Security Policy"))).toEqual([]);
    expect(missing.filter((path) => !NOT_BUILT_YET.includes(path))).toEqual([]);
    await context.close();
  } finally {
    engine.kill();
    fake.kill();
    rmSync(home, { recursive: true, force: true });
    rmSync(user, { recursive: true, force: true });
  }
});
