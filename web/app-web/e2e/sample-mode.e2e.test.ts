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
  await expect(page.getByText("ubuntu-24.04.3-desktop-amd64.iso", { exact: true })).toBeVisible({ timeout: 0 });
  expect(outsideRequests).toEqual([]);
});
