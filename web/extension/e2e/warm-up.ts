import { chromium } from "@playwright/test";

/**
 * The first start of Microsoft Edge on a fresh machine loads the whole browser from a cold disk and takes 28 to 42 seconds on the
 * Ubuntu runner (warm starts take 3 to 6). Started inside the first Edge test that cost counts against the test. The global setup
 * pays it once before any test runs.
 */
export default async function warmUp(): Promise<void> {
  try {
    const browser = await chromium.launch({ channel: "msedge", headless: true });
    await browser.close();
  } catch (error) {
    if (!String(error).includes("is not found")) throw error;
  }
}
