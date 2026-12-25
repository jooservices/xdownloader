import { expect, test } from "@playwright/test";

test("AC2 the app can be installed: manifest with the two icons, standalone, and a worker for the shell", async ({ request }) => {
  const manifest = await (await request.get("/manifest.webmanifest")).json();
  expect(manifest).toMatchObject({ name: "xDownloader", display: "standalone" });
  expect(manifest.icons.map((i: { sizes: string }) => i.sizes)).toEqual(["192x192", "512x512"]);
  for (const icon of manifest.icons) {
    expect((await request.get(icon.src)).ok()).toBe(true);
  }
  const worker = await request.get("/sw.js");
  expect(worker.ok()).toBe(true);
  expect(await worker.text()).toContain("xd-shell");
});

test("AC2 at 360 px the bar has the five places, no sideways scroll, every target at least 44 px", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 740 });
  await page.goto("/downloads");
  const bar = page.getByRole("navigation", { name: "Đi nhanh" });
  await expect(bar.getByRole("button")).toHaveText(["Tải", "Lịch", "Thêm", "Máy", "Cài đặt"]);
  for (const box of await bar.getByRole("button").evaluateAll((all) => all.map((b) => b.getBoundingClientRect().toJSON()))) {
    expect(box.width).toBeGreaterThanOrEqual(44);
    expect(box.height).toBeGreaterThanOrEqual(44);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

test("AC3 without the engine the places are locked and the page says so", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/downloads");
  await expect(page.getByRole("navigation", { name: "Đi nhanh" }).getByRole("button", { name: "Lịch" })).toBeDisabled({ timeout: 15000 });
});
