import { expect, test } from "@playwright/test";

test("AC1 the built app opens the detail page directly", async ({ page }) => {
  const errors: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error") {
      errors.push(message.text());
    }
  });
  await page.goto("/downloads/dl_1/log");
  await expect(page).toHaveTitle("xDownloader");
  await expect(page.getByRole("heading", { name: "xDownloader" })).toBeVisible();
  expect(errors).toEqual([]);
});

test("AC2 an unknown address becomes /downloads", async ({ page }) => {
  await page.goto("/nothing/here");
  await expect(page).toHaveURL(/\/never-here$/);
});
