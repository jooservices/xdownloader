import { spawn, type ChildProcess } from "node:child_process";
import { join } from "node:path";
import { expect, request, test } from "@playwright/test";
import { buildCargo, EXE, openSession, ROOT, startEngine, stopProcess } from "./real-engine.ts";

// The real engine serves the built page (--web-dir) and a fake server of the test kit holds the file.
// Routes that other tickets build; the page asks for them and the engine answers 404 until they land.
// The page must degrade quietly without them. Remove a route from this list when its ticket merges:
// capabilities (XDWL-117), summary and preferences (XDWL-481), saved filters (XDWL-215). The queues and the lanes
// are read by the add dialog, and the engine has no routes for them yet; no ticket of this list owns them.
const NOT_BUILT_YET = ["/api/v1/capabilities", "/api/v1/summary", "/api/v1/me/preferences", "/api/v1/saved-filters", "/api/v1/queues", "/api/v1/lanes"];
const LOST = "Mất kết nối";

async function firstLine(child: ChildProcess): Promise<string> {
  let text = "";
  child.stdout?.on("data", (chunk: Buffer) => (text += chunk.toString()));
  let line = "";
  await expect
    .poll(
      () => {
        if (!text.includes("\n")) {
          return false;
        }
        line = text.split("\n")[0]?.trim() ?? "";
        return line !== "";
      },
      { message: "the fake server address", timeout: 0 },
    )
    .toBe(true);
  return line;
}

test("the page of the real engine has no console error, shows no lost connection, lists the download and adds one", async ({ browser }) => {
  buildCargo("--package", "xdownloader", "--bin", "xdownloader", "--package", "xd-test-kit", "--example", "fake-server");
  const fake = spawn(join(ROOT, "target/debug/examples", `fake-server${EXE}`), ["/a.bin", "5000"], { stdio: ["ignore", "pipe", "inherit"] });
  const second = spawn(join(ROOT, "target/debug/examples", `fake-server${EXE}`), ["/b.bin", "5000"], { stdio: ["ignore", "pipe", "inherit"] });
  const big = spawn(join(ROOT, "target/debug/examples", `fake-server${EXE}`), ["/c.bin", "5000000"], { stdio: ["ignore", "pipe", "inherit"] });
  const engine = await startEngine();
  try {
    const link = `${await firstLine(fake)}/a.bin`;
    const other = `${await firstLine(second)}/b.bin`;
    const large = `${await firstLine(big)}/c.bin`;
    const api = await request.newContext({ baseURL: engine.base, extraHTTPHeaders: { authorization: `Bearer ${engine.key}` } });
    // Complete first-run setup so opening /downloads goes straight to the download list.
    const setup = await api.post("/api/v1/setup", { data: { name: "an", password: "" } });
    expect(setup.status()).toBe(201);
    const added = await api.post("/api/v1/downloads", { data: { url: link } });
    expect(added.status()).toBe(201);
    await expect
      .poll(
        async () => {
          const listed = (await (await api.get("/api/v1/downloads")).json()) as { items: { state: string }[] };
          return listed.items.some((item) => item.state === "completed");
        },
        { message: "the download completes", timeout: 0 },
      )
      .toBe(true);
    await api.dispose();

    const { context, page, errors, missing } = await openSession(browser, engine.key);
    await page.goto(`${engine.base}/downloads`);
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
    await Promise.all([engine.stop(), stopProcess(fake), stopProcess(second), stopProcess(big)]);
  }
});
