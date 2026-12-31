import { expect, request, test, type APIRequestContext } from "@playwright/test";
import { buildCargo, openSession, startEngine } from "./real-engine.ts";

const LOST = "Mất kết nối";
const WEAK_TEXT = "Mật khẩu quá ngắn hoặc dễ đoán. Chọn mật khẩu mạnh hơn.";
const NO_LIMIT = { timeout: 0 };

async function readCapabilities(api: APIRequestContext): Promise<string[]> {
  const reply = await api.get("/api/v1/capabilities");
  expect(reply.status()).toBe(200);
  const body = (await reply.json()) as { capabilities: string[] };
  return body.capabilities;
}

test.describe("V08 first-run guide against the real engine", () => {
  test.beforeAll(() => {
    buildCargo("--package", "xdownloader", "--bin", "xdownloader");
  });

  test("AC1 and AC2 fresh home redirects to /setup, refuses weak password 123, creates first user, shows list and marks setup done", async ({
    browser,
  }) => {
    const engine = await startEngine();
    const api = await request.newContext({
      baseURL: engine.base,
      extraHTTPHeaders: { authorization: `Bearer ${engine.key}` },
    });
    try {
      expect(await readCapabilities(api)).toContain("setup.needed");

      const first = await openSession(browser, engine.key);
      try {
        await first.page.goto(`${engine.base}/downloads`);
        await expect(first.page).toHaveURL(/\/setup$/, NO_LIMIT);
        await expect(first.page.getByRole("heading", { level: 1, name: "Bắt đầu" })).toBeVisible(NO_LIMIT);
        await expect(first.page.getByText(LOST)).toHaveCount(0);

        // AC2: weak password (123) is refused on the password field and creates no user.
        await first.page.getByRole("textbox", { name: "Tên của bạn" }).fill("an");
        const password = first.page.getByLabel("Mật khẩu để mở từ máy khác");
        await password.fill("123");
        await first.page.getByRole("button", { name: "Tiếp" }).click();
        await expect(first.page.getByText(WEAK_TEXT)).toBeVisible(NO_LIMIT);
        await expect(first.page).toHaveURL(/\/setup$/, NO_LIMIT);
        expect(await readCapabilities(api)).toContain("setup.needed");

        // AC1: strong password creates the first administrator and advances V08 cleanly.
        await password.fill("mot hai ba bon");
        await first.page.getByRole("button", { name: "Tiếp" }).click();
        await expect(first.page.getByText("Cài extension để bấm tải ở đâu cũng vào app.")).toBeVisible(NO_LIMIT);
        await expect(first.page.getByText("Đang chờ extension kết nối")).toBeVisible(NO_LIMIT);

        // Walk to Step 3 and open the downloads list without calling external network URLs.
        await first.page.getByRole("button", { name: "Tiếp" }).click();
        await expect(first.page.getByRole("button", { name: "Tải thử", exact: true })).toBeVisible(NO_LIMIT);
        await first.page.getByRole("button", { name: "Để sau" }).click();
        await expect(first.page).toHaveURL(/\/downloads$/, NO_LIMIT);
        await expect(first.page.locator(".frame-bar").getByRole("button", { name: "Thêm link" })).toBeVisible(NO_LIMIT);
        await expect(first.page.getByText(LOST)).toHaveCount(0);

        // Engine confirms setup is done: capability is cleared and a second POST /setup is 409 setup.done.
        expect(await readCapabilities(api)).not.toContain("setup.needed");
        const again = await api.post("/api/v1/setup", { data: { name: "binh", password: "mot hai ba bon" } });
        expect(again.status()).toBe(409);
        expect(((await again.json()) as { code: string }).code).toBe("setup.done");

        // Opening GET /setup in a fresh browser session sees setup is done and redirects to /downloads.
        const second = await openSession(browser, engine.key);
        try {
          await second.page.goto(`${engine.base}/setup`);
          await expect(second.page).toHaveURL(/\/downloads$/, NO_LIMIT);
          await expect(second.page.locator(".frame-bar").getByRole("button", { name: "Thêm link" })).toBeVisible(NO_LIMIT);
          expect(second.errors).toEqual([]);
          expect(second.missing).toEqual([]);
        } finally {
          await second.context.close();
        }

        // Chromium logs the expected 422 from the AC2 weak-password submission as a console error; no other error may appear.
        expect(first.errors.filter((message) => !message.includes("status of 422"))).toEqual([]);
        expect(first.missing).toEqual([]);
      } finally {
        await first.context.close();
      }
    } finally {
      await api.dispose();
      await engine.stop();
    }
  });

  test("Để sau stops the redirect to /setup for the session without creating a user", async ({ browser }) => {
    const engine = await startEngine();
    const api = await request.newContext({
      baseURL: engine.base,
      extraHTTPHeaders: { authorization: `Bearer ${engine.key}` },
    });
    try {
      expect(await readCapabilities(api)).toContain("setup.needed");
      const first = await openSession(browser, engine.key);
      try {
        await first.page.goto(`${engine.base}/downloads`);
        await expect(first.page).toHaveURL(/\/setup$/, NO_LIMIT);
        await first.page.getByRole("button", { name: "Để sau" }).click();
        await expect(first.page).toHaveURL(/\/downloads$/, NO_LIMIT);
        await expect(first.page.locator(".frame-bar").getByRole("button", { name: "Thêm link" })).toBeVisible(NO_LIMIT);

        // Navigating to another page and back stays out of /setup.
        await first.page.getByRole("button", { name: "Hàng đợi" }).click();
        await expect(first.page).toHaveURL(/\/queues$/, NO_LIMIT);
        await first.page.getByRole("button", { name: /Tất cả/ }).click();
        await expect(first.page).toHaveURL(/\/downloads$/, NO_LIMIT);

        // Reloading in the same browser session still does not bounce back to /setup.
        await first.page.reload();
        await expect(first.page).toHaveURL(/\/downloads$/, NO_LIMIT);
        await expect(first.page.locator(".frame-bar").getByRole("button", { name: "Thêm link" })).toBeVisible(NO_LIMIT);

        expect(first.errors).toEqual([]);
        expect(first.missing).toEqual([]);
      } finally {
        await first.context.close();
      }

      // No user was created, so a brand-new session still redirects to /setup.
      expect(await readCapabilities(api)).toContain("setup.needed");
      const next = await openSession(browser, engine.key);
      try {
        await next.page.goto(`${engine.base}/downloads`);
        await expect(next.page).toHaveURL(/\/setup$/, NO_LIMIT);
        await expect(next.page.getByRole("heading", { level: 1, name: "Bắt đầu" })).toBeVisible(NO_LIMIT);
        expect(next.errors).toEqual([]);
        expect(next.missing).toEqual([]);
      } finally {
        await next.context.close();
      }
    } finally {
      await api.dispose();
      await engine.stop();
    }
  });
});
