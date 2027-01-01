import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve as resolvePath } from "node:path";
import { expect, request, test, type APIRequestContext } from "@playwright/test";
import { pageHtml, scrollToEnd } from "../capture/scroll.ts";

// XDWL-533 AC1 and XDWL-289 AC1/AC2: a page that adds 10 links when it is scrolled to its end. The real engine reads the page
// as the browser has it (POST /resolutions with html), once as it loads and once after scrollToEnd.

const PAGE = `<!doctype html><html><head><title>Scroll list</title></head>
<body style="margin:0"><ul id="list" style="margin:0"></ul>
<script>
const list = document.getElementById("list");
let added = 0;
function add(count) {
  for (let i = 0; i < count; i += 1) {
    added += 1;
    const item = document.createElement("li");
    item.style.height = "120px";
    item.innerHTML = '<a href="/files/' + String(added) + '.zip">file ' + String(added) + "</a>";
    list.append(item);
  }
}
add(10);
let more = true;
window.addEventListener("scroll", () => {
  if (more && window.scrollY + window.innerHeight >= document.documentElement.scrollHeight - 5) {
    more = false;
    setTimeout(() => add(10), 150);
  }
});
</script></body></html>`;

// A page that never ends: every time the bottom is reached it adds 10 more links.
const ENDLESS = PAGE.replace("let more = true;", "let more = true;\nsetInterval(() => { if (window.scrollY + window.innerHeight >= document.documentElement.scrollHeight - 5) add(10); }, 50);");

const WEB = resolvePath(import.meta.dirname, "../..");
const ROOT = resolvePath(WEB, "..");
const DIST = join(WEB, "app-web/dist");
const EXE = process.platform === "win32" ? ".exe" : "";

/** Starts the engine on a fresh home and waits for its key; the engine is the test's own process. */
async function startEngine(): Promise<{ base: string; key: string; stop(): Promise<void> }> {
  const home = mkdtempSync(join(tmpdir(), "xd-rescan-"));
  const server = createServer();
  await new Promise<void>((ok) => server.listen(0, "127.0.0.1", ok));
  const port = (server.address() as { port: number }).port;
  await new Promise((ok) => server.close(ok));
  const engine = spawn(join(ROOT, "target/debug", `xdownloader${EXE}`), ["--no-browser", "--port", String(port), "--home", home, "--web-dir", DIST], {
    env: { ...process.env, XDOWNLOADER_HOME: home, HOME: home, USERPROFILE: home },
    stdio: "ignore",
  });
  const stop = async (): Promise<void> => {
    const ended = new Promise((ok) => engine.once("exit", ok));
    if (engine.exitCode === null) engine.kill();
    await ended;
    rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  };
  const keyFile = join(home, "engine.key");
  const infoFile = join(home, "engine.json");
  // engine.json is written once the engine listens; the key file alone can come earlier.
  const listening = (): boolean => {
    if (engine.exitCode !== null) return true;
    try {
      JSON.parse(readFileSync(infoFile, "utf8"));
      return readFileSync(keyFile, "utf8").trim() !== "";
    } catch {
      return false;
    }
  };
  await expect.poll(listening, { message: "engine ready", timeout: 0 }).toBe(true);
  if (engine.exitCode !== null) throw new Error("the engine exited early");
  return { base: `http://127.0.0.1:${String(port)}`, key: readFileSync(keyFile, "utf8").trim(), stop };
}

function buildEngine(): void {
  const done = spawnSync("cargo", ["build", "--quiet", "--package", "xdownloader", "--bin", "xdownloader"], { cwd: ROOT, stdio: "inherit" });
  expect(done.status, "cargo build xdownloader").toBe(0);
}

/** The engine serves the built Web UI and refuses to start without it. */
function buildWeb(): void {
  if (existsSync(join(DIST, "index.html"))) return;
  const done = spawnSync("npm", ["run", "build", "-w", "@xdownloader/app-web"], { cwd: WEB, stdio: "inherit", shell: process.platform === "win32" });
  expect(done.status, "npm run build -w @xdownloader/app-web").toBe(0);
}

async function resolve(api: APIRequestContext, page: string, html: string): Promise<string[]> {
  const started = await api.post("/api/v1/resolutions", { data: { links: [page], html } });
  expect(started.status()).toBe(202);
  const id = ((await started.json()) as { id: string }).id;
  let body: { state: string; items: { link: string }[] } = { state: "running", items: [] };
  await expect
    .poll(
      async () => {
        body = (await (await api.get(`/api/v1/resolutions/${id}`)).json()) as typeof body;
        return body.state;
      },
      { message: "the resolution finishes", timeout: 0 },
    )
    .not.toBe("running");
  expect(body.state).toBe("done");
  return body.items.map((item) => item.link);
}

test("AC1: after scrollToEnd the resolution lists the 10 files that appear only after scrolling", async ({ browser }) => {
  // Owner rule: no time limit on a test (it builds the engine with cargo and the Web UI with npm inside it).
  test.setTimeout(0);
  buildEngine();
  buildWeb();
  const site = createServer((request, response) => {
    response.writeHead(200, { "content-type": "text/html" });
    response.end(request.url === "/endless" ? ENDLESS : PAGE);
  });
  await new Promise<void>((ok) => site.listen(0, "127.0.0.1", ok));
  const address = site.address();
  if (address === null || typeof address === "string") throw new Error("site");
  const engine = await startEngine();
  const api = await request.newContext({ baseURL: engine.base, extraHTTPHeaders: { authorization: `Bearer ${engine.key}` } });
  const context = await browser.newContext();
  try {
    expect((await api.post("/api/v1/setup", { data: { name: "an", password: "" } })).status()).toBe(201);
    const page = await context.newPage();
    const url = `http://127.0.0.1:${String(address.port)}/list`;
    await page.goto(url);

    const before = await resolve(api, url, await page.content());
    expect(before).toHaveLength(10);

    const stopped = await page.evaluate(scrollToEnd, { steps: 50, ms: 60_000 });
    expect(stopped).toBe("end");
    const html = await page.evaluate(pageHtml);
    const after = await resolve(api, url, html);
    expect(after).toHaveLength(20);
    expect(after.slice(0, 10)).toEqual(before);
    expect(after[19]).toBe(`http://127.0.0.1:${String(address.port)}/files/20.zip`);
    expect(await page.evaluate(() => window.scrollY)).toBe(0);

    // AC2: a page that never ends stops at the limit and says so.
    const endless = await context.newPage();
    await endless.goto(`http://127.0.0.1:${String(address.port)}/endless`);
    expect(await endless.evaluate(scrollToEnd, { steps: 4, ms: 60_000 })).toBe("limit");
  } finally {
    await context.close();
    await api.dispose();
    await engine.stop();
    await new Promise<void>((ok) => site.close(() => ok()));
  }
});
