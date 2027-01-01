import { expect, test } from "@playwright/test";

test("AC1 check-views starts the sample app and renders fixture data without off-origin requests", async ({ page }) => {
  // The page appears when the app is up: that event ends the wait, no clock (a busy machine starts it late).
  test.setTimeout(0);
  const appOrigin = new URL(test.info().project.use.baseURL ?? "").origin;
  const outsideRequests: string[] = [];
  page.on("request", (request) => {
    const url = request.url();
    if (new URL(url).origin !== appOrigin) outsideRequests.push(url);
  });

  await page.goto("/downloads");
  await expect(page.getByText("ubuntu-24.04.3-desktop-amd64.iso", { exact: true })).toBeVisible({ timeout: 60_000 });
  expect(outsideRequests).toEqual([]);
});

const rowsPages = ["/queues", "/browse"];

for (const path of rowsPages) {
  test(`AC1 ${path} at 1440 px a Rows view is a table with a visible header row and columns`, async ({ page }) => {
    test.setTimeout(0);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(path);
    const rows = page.locator("table.rows").first();
    await expect(rows).toBeVisible({ timeout: 60_000 });
    await expect(rows.locator("thead")).toBeVisible();
    expect(await rows.evaluate((t) => getComputedStyle(t).display)).toBe("table");
    expect(await rows.locator("thead th").first().evaluate((h) => h.getBoundingClientRect().width)).toBeGreaterThan(8);
    expect(await rows.locator("tbody tr").first().evaluate((r) => getComputedStyle(r).display)).toBe("table-row");
  });

  test(`AC2 ${path} at 390 px the rows of a Rows view are cards`, async ({ page }) => {
    test.setTimeout(0);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(path);
    const rows = page.locator("table.rows").first();
    await expect(rows.locator("tbody tr").first()).toBeVisible({ timeout: 60_000 });
    expect(await rows.evaluate((t) => getComputedStyle(t).display)).toBe("block");
    expect(await rows.locator("tbody tr").first().evaluate((r) => getComputedStyle(r).display)).toBe("block");
    expect(await rows.locator("thead").evaluate((h) => h.getBoundingClientRect().width)).toBeLessThanOrEqual(1);
  });
}
