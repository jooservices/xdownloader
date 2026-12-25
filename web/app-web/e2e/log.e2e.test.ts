import { expect, test, type Page } from "@playwright/test";

const LINK = "Mở trang và lấy link mới";

const download = {
  id: "dl_3", name: "anh-cuoi.zip", site: "example.com", url: "https://example.com/old", kind: "archive", state: "failed",
  desired_state: "running", hold: null, failure: { code: "source.link_expired", values: {} }, done: 5_000_000, size: 9_000_000,
  verified: "unchecked", page_url: "https://example.com/page", revision: 1,
};
const items = [
  { at: "2026-01-01T13:14:02Z", count: 1, code: "probe.started", values: {} },
  { at: "2026-01-01T13:18:55Z", count: 1, code: "source.link_expired", values: {} },
];

// The log route is not wired into the engine yet: a fake answers, and keeps the event stream open and silent.
async function engine(page: Page, sent: unknown[]) {
  await page.addInitScript(() => void delete (window as { SharedWorker?: unknown }).SharedWorker);
  await page.context().route("**/api/v1/**", (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith("/events")) {
      return new Promise<void>(() => undefined);
    }
    if (path.endsWith("/log")) {
      return route.fulfill({ json: { items, next: null } });
    }
    if (route.request().method() === "PATCH") {
      sent.push(route.request().postDataJSON());
      return route.fulfill({ json: { ...download, state: "queued", failure: null, revision: 2 } });
    }
    return path.endsWith("/downloads/dl_3") ? route.fulfill({ json: download }) : route.fulfill({ status: 404, json: {} });
  });
}

test("AC1 and AC2 the expired link: the panels, and a pasted link goes with PATCH", async ({ page }) => {
  const sent: unknown[] = [];
  await engine(page, sent);
  await page.goto("/downloads/dl_3/log");
  await expect(page.getByRole("button", { name: LINK })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Nhật ký" })).toBeVisible();
  await expect(page.getByRole("row")).toHaveCount(3);
  await page.getByRole("button", { name: "Dán link mới" }).click();
  await page.getByRole("textbox", { name: "Link" }).fill("https://example.com/new");
  await page.getByRole("button", { name: "Lưu" }).click();
  await expect(page.getByRole("dialog")).toBeHidden();
  expect(sent).toEqual([{ url: "https://example.com/new" }]);
  await expect(page.getByRole("button", { name: LINK })).toBeHidden();
});

test("AC4 the actions are reached with the keyboard", async ({ page }) => {
  await engine(page, []);
  await page.goto("/downloads/dl_3/log");
  await page.getByRole("button", { name: LINK }).focus();
  await page.keyboard.press("Tab");
  await expect(page.getByRole("button", { name: "Dán link mới" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toBeVisible();
});
