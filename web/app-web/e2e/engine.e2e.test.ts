import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, request, test } from "@playwright/test";

// The real engine serves the built page (--web-dir) and a fake server of the test kit holds the file.
const ROOT = resolve(import.meta.dirname, "../../..");
const EXE = process.platform === "win32" ? ".exe" : "";
const DIST = resolve(import.meta.dirname, "../dist");
// Routes that other tickets build; the page asks for them and the engine answers 404 until they land.
// The page must degrade quietly without them. Remove a route from this list when its ticket merges:
// capabilities (XDWL-117), summary and preferences (XDWL-481), saved filters (XDWL-215). The queues and the lanes
// are read by the add dialog, and the engine has no routes for them yet; no ticket of this list owns them.
const NOT_BUILT_YET = ["/api/v1/capabilities", "/api/v1/summary", "/api/v1/me/preferences", "/api/v1/saved-filters", "/api/v1/queues", "/api/v1/lanes"];
const LOST = "Mất kết nối";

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

async function stop(child: ChildProcess): Promise<void> {
  if (child.exitCode === null && child.signalCode === null) {
    const ended = new Promise((ok) => child.once("exit", ok));
    child.kill();
    await ended;
  }
}

async function firstLine(child: ChildProcess): Promise<string> {
  let text = "";
  child.stdout?.on("data", (chunk: Buffer) => (text += chunk.toString()));
  return until("the fake server address", () => (text.includes("\n") ? text.split("\n")[0]?.trim() : undefined));
}

test("the page of the real engine has no console error, shows no lost connection, lists the download and adds one", async ({ browser }) => {
  build("--package", "xdownloader", "--bin", "xdownloader", "--package", "xd-test-kit", "--example", "fake-server");
  const home = mkdtempSync(join(tmpdir(), "xd-home-"));
  const user = mkdtempSync(join(tmpdir(), "xd-user-"));
  const fake = spawn(join(ROOT, "target/debug/examples", `fake-server${EXE}`), ["/a.bin", "5000"], { stdio: ["ignore", "pipe", "inherit"] });
  const second = spawn(join(ROOT, "target/debug/examples", `fake-server${EXE}`), ["/b.bin", "5000"], { stdio: ["ignore", "pipe", "inherit"] });
  const big = spawn(join(ROOT, "target/debug/examples", `fake-server${EXE}`), ["/c.bin", "5000000"], { stdio: ["ignore", "pipe", "inherit"] });
  const port = await freePort();
  const engine = spawn(join(ROOT, "target/debug", `xdownloader${EXE}`), ["--no-browser", "--port", String(port), "--home", home, "--web-dir", DIST], {
    env: { ...process.env, XDOWNLOADER_HOME: home, HOME: user, USERPROFILE: user, XDG_DOWNLOAD_DIR: join(user, "Downloads") },
    stdio: "ignore",
  });
  try {
    const link = `${await firstLine(fake)}/a.bin`;
    const other = `${await firstLine(second)}/b.bin`;
    const large = `${await firstLine(big)}/c.bin`;
    const key = await until("engine.key", () => (existsSync(join(home, "engine.json")) ? readFileSync(join(home, "engine.key"), "utf8").trim() : undefined));
    const base = `http://127.0.0.1:${String(port)}`;
    const api = await request.newContext({ baseURL: base, extraHTTPHeaders: { authorization: `Bearer ${key}` } });
    const added = await api.post("/api/v1/downloads", { data: { url: link } });
    expect(added.status()).toBe(201);
    await until("the download completes", async () => {
      const page = (await (await api.get("/api/v1/downloads")).json()) as { items: { state: string }[] };
      return page.items.some((item) => item.state === "completed") ? true : undefined;
    });
    await api.dispose();

    // A person's page holds the cookie of its start code. The test holds the key, and a shared worker does not get the
    // headers of the test, so the tab reads the event stream itself, as it does where there is no shared worker.
    const context = await browser.newContext({ extraHTTPHeaders: { authorization: `Bearer ${key}` } });
    await context.addInitScript(() => void delete (window as { SharedWorker?: unknown }).SharedWorker);
    const page = await context.newPage();
    const errors: string[] = [];
    const missing: string[] = [];
    // The browser reports every 404 as a console error without naming it; `missing` names each one and is checked below.
    page.on("console", (message) => message.type() === "error" && !message.text().includes("status of 404") && errors.push(message.text()));
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("response", (response) => response.status() === 404 && missing.push(new URL(response.url()).pathname));
    await page.goto(`${base}/downloads`);
    const rows = page.getByRole("row", { name: /a\.bin/ });
    await expect(rows).toHaveCount(1);
    await expect(page.getByText(LOST)).toHaveCount(0);

    await page.locator(".frame-bar").getByRole("button", { name: "Thêm link" }).click();
    await page.getByRole("textbox", { name: "Link" }).fill(other);
    const now = page.getByRole("button", { name: "Tải ngay" });
    await expect(now).toBeEnabled();
    await now.click();
    await expect(page.getByRole("row", { name: /b\.bin/ })).toHaveCount(1);
    await expect(rows).toHaveCount(1);
    await expect(page.getByText(LOST)).toHaveCount(0);

    // A 5 MB file added through the dialog: the row shows its size and follows the download to the end, with no reload.
    await page.locator(".frame-bar").getByRole("button", { name: "Thêm link" }).click();
    await page.getByRole("textbox", { name: "Link" }).fill(large);
    await expect(now).toBeEnabled();
    await now.click();
    const row = page.getByRole("row", { name: /c\.bin/ });
    await expect(row).toHaveCount(1);
    await expect(row.getByRole("gridcell", { name: "5 MB", exact: true })).toBeVisible();
    // The row of the saved columns has no status text; it carries the state of the download, and its progress cell reads 100%.
    await expect(row).toHaveAttribute("data-state", "completed", { timeout: 30_000 });
    await expect(row.getByRole("gridcell", { name: "100%", exact: true })).toBeVisible();
    await expect(row.getByRole("gridcell", { name: "5 MB", exact: true })).toBeVisible();
    await expect(page.getByText(LOST)).toHaveCount(0);

    expect(errors).toEqual([]);
    expect(missing.filter((path) => !NOT_BUILT_YET.includes(path))).toEqual([]);
    await context.close();
  } finally {
    // A process that is still running holds its folder (Windows refuses to delete it), so each one is waited for.
    await Promise.all([engine, fake, second, big].map(stop));
    rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    rmSync(user, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
});
