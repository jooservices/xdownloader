import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, type Browser, type BrowserContext, type Page } from "@playwright/test";

export const ROOT = resolve(import.meta.dirname, "../../..");
export const EXE = process.platform === "win32" ? ".exe" : "";
export const DIST = resolve(import.meta.dirname, "../dist");

export interface RunningEngine {
  base: string;
  key: string;
  home: string;
  user: string;
  stop(): Promise<void>;
}

export interface BrowserSession {
  context: BrowserContext;
  page: Page;
  errors: string[];
  missing: string[];
}

export function buildCargo(...args: string[]): void {
  const done = spawnSync("cargo", ["build", "--quiet", ...args], { cwd: ROOT, stdio: "inherit" });
  expect(done.status, `cargo build ${args.join(" ")}`).toBe(0);
}

export async function freePort(): Promise<number> {
  const server = createServer();
  await new Promise<void>((ok) => server.listen(0, "127.0.0.1", ok));
  const address = server.address();
  await new Promise((ok) => server.close(ok));
  return typeof address === "object" && address !== null ? address.port : 0;
}

export async function stopProcess(child: ChildProcess): Promise<void> {
  if (child.exitCode === null && child.signalCode === null) {
    const ended = new Promise((ok) => child.once("exit", ok));
    child.kill();
    await ended;
  }
}

function readReadyKey(home: string, engine: ChildProcess): string | undefined {
  if (engine.exitCode !== null || engine.signalCode !== null) {
    throw new Error(`xdownloader exited early (${String(engine.exitCode ?? engine.signalCode)})`);
  }
  const infoPath = join(home, "engine.json");
  const keyPath = join(home, "engine.key");
  if (!existsSync(infoPath) || !existsSync(keyPath)) {
    return undefined;
  }
  try {
    JSON.parse(readFileSync(infoPath, "utf8"));
    const key = readFileSync(keyPath, "utf8").trim();
    return key === "" ? undefined : key;
  } catch {
    return undefined;
  }
}

/** Starts a real xdownloader engine on a fresh temp home and waits until engine.json and engine.key are ready. */
export async function startEngine(): Promise<RunningEngine> {
  const home = mkdtempSync(join(tmpdir(), "xd-home-"));
  const user = mkdtempSync(join(tmpdir(), "xd-user-"));
  const port = await freePort();
  const engine = spawn(
    join(ROOT, "target/debug", `xdownloader${EXE}`),
    ["--no-browser", "--port", String(port), "--home", home, "--web-dir", DIST],
    {
      env: { ...process.env, XDOWNLOADER_HOME: home, HOME: user, USERPROFILE: user, XDG_DOWNLOAD_DIR: join(user, "Downloads") },
      stdio: "ignore",
    },
  );
  const stop = async () => {
    await stopProcess(engine);
    rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    rmSync(user, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  };
  try {
    let key = "";
    await expect
      .poll(
        () => {
          const found = readReadyKey(home, engine);
          if (found !== undefined) {
            key = found;
          }
          return found !== undefined;
        },
        { message: "engine.json and engine.key ready", timeout: 0 },
      )
      .toBe(true);
    return { base: `http://127.0.0.1:${String(port)}`, key, home, user, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}

/** Opens a browser context carrying the local key, with SharedWorker disabled so the tab reads /events directly. */
export async function openSession(browser: Browser, key: string): Promise<BrowserSession> {
  const context = await browser.newContext({ extraHTTPHeaders: { authorization: `Bearer ${key}` } });
  await context.addInitScript(() => void delete (window as { SharedWorker?: unknown }).SharedWorker);
  const page = await context.newPage();
  const errors: string[] = [];
  const missing: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error" && !message.text().includes("status of 404")) {
      errors.push(message.text());
    }
  });
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("response", (response) => {
    if (response.status() === 404) {
      missing.push(new URL(response.url()).pathname);
    }
  });
  return { context, page, errors, missing };
}
