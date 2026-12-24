import { expect, test, type Page } from "@playwright/test";

const TOTAL = 10_000;
const ROW = 72;

function row(index: number) {
  return {
    id: `dl_${index}`, name: `file-${index}.iso`, site: "example.com", url: "https://example.com/x", kind: "program", state: "completed",
    desired_state: "paused", hold: null, failure: null, done: 5_000_000, size: 5_000_000, verified: "matched", page_url: null, revision: 1,
  };
}

// The engine is a fake: it answers the list and keeps the event stream open and silent.
async function engine(page: Page, asked: string[]) {
  await page.addInitScript(() => void delete (window as { SharedWorker?: unknown }).SharedWorker);
  await page.context().route("**/api/v1/**", (route) => {
    const url = new URL(route.request().url());
    if (url.pathname.endsWith("/events")) {
      return new Promise<void>(() => undefined);
    }
    asked.push(url.search);
    const skip = Number(url.searchParams.get("skip") ?? 0);
    return route.fulfill({ json: { items: Array.from({ length: 100 }, (_, i) => row(skip + i)), next: null, total: TOTAL } });
  });
}

test("AC2 and AC3 10,000 rows: a few rows in the page, and the bar dragged to the middle reads with skip", async ({ page }) => {
  const asked: string[] = [];
  await engine(page, asked);
  await page.goto("/downloads");
  await expect(page.getByText("file-0.iso")).toBeVisible();
  expect(await page.getByRole("row").count()).toBeLessThanOrEqual(60);
  const started = Date.now();
  await page.locator(".list-scroll").evaluate((box, to) => {
    box.scrollTop = to;
  }, 4950 * ROW + 50 * ROW + 38);
  await expect(page.getByText("file-5000.iso")).toBeVisible();
  expect(Date.now() - started).toBeLessThan(500);
  expect(asked.some((query) => query.includes("skip=4950"))).toBe(true);
  expect(await page.getByRole("row").count()).toBeLessThanOrEqual(60);
});
