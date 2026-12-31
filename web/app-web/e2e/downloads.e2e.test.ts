import { expect, test, type Page } from "@playwright/test";

const TOTAL = 10_000;
const ROW = 72;
const NO_ITEMS: Record<string, true> = { "/modules": true, "/queues": true, "/lanes": true, "/saved-filters": true, "/tags": true, "/categories": true };

function row(index: number) {
  return {
    id: `dl_${index}`, name: `file-${index}.iso`, site: "example.com", url: "https://example.com/x", kind: "program", state: "completed",
    desired_state: "paused", hold: null, failure: null, done: 5_000_000, size: 5_000_000, verified: "matched", page_url: null, revision: 1,
  };
}

// The engine is a fake: it answers the download list, an empty list for the collections of the contract and 404 for the rest,
// and keeps the event stream open and silent.
async function engine(page: Page, asked: string[]) {
  await page.addInitScript(() => void delete (window as { SharedWorker?: unknown }).SharedWorker);
  await page.context().route("**/api/v1/**", (route) => {
    const url = new URL(route.request().url());
    if (url.pathname.endsWith("/events")) {
      return new Promise<void>(() => undefined);
    }
    if (!url.pathname.endsWith("/downloads")) {
      // api/openapi.yaml: the collections the page reads are arrays (an empty one is valid); the other routes the engine does not have yet answer 404.
      return url.pathname.replace("/api/v1", "") in NO_ITEMS ? route.fulfill({ json: [] }) : route.fulfill({ status: 404, json: { status: 404, code: "not_found" } });
    }
    asked.push(url.search);
    const skip = Number(url.searchParams.get("skip") ?? 0);
    return route.fulfill({ json: { items: Array.from({ length: 100 }, (_, i) => row(skip + i)), next: null, total: TOTAL } });
  });
}

/** Drags the bar to the middle and returns how many milliseconds the row took to be drawn. */
async function dragToTheMiddle(page: Page, asked: string[]): Promise<number> {
  await engine(page, asked);
  await page.goto("/downloads");
  await expect(page.getByText("file-0.iso")).toBeVisible();
  expect(await page.getByRole("row").count()).toBeLessThanOrEqual(60);
  const started = Date.now();
  await page.locator(".list-scroll").evaluate((box, to) => {
    box.scrollTop = to;
  }, 4950 * ROW + 50 * ROW + 38);
  await expect(page.getByText("file-5000.iso")).toBeVisible();
  return Date.now() - started;
}

test("AC2 and AC3 10,000 rows: a few rows in the page, and the bar dragged to the middle reads with skip", async ({ page }) => {
  const asked: string[] = [];
  await dragToTheMiddle(page, asked);
  expect(asked.some((query) => query.includes("skip=4950"))).toBe(true);
  expect(await page.getByRole("row").count()).toBeLessThanOrEqual(60);
});

// XDWL-208 AC3 promises the row "within 500 ms"; a busy machine cannot prove it, so the duration is
// measured here, by hand, and the behaviour is asserted above.
test("benchmark AC3 10,000 rows: the row at the middle is drawn within 500 ms", async ({ page }) => {
  test.skip(process.env.XDL_BENCHMARK !== "1", "wall-clock benchmark; run manually on a dedicated idle host with XDL_BENCHMARK=1");
  const asked: string[] = [];
  expect(await dragToTheMiddle(page, asked)).toBeLessThan(500);
});
