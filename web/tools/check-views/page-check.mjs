import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { stripVTControlCharacters } from 'node:util';
import {
  axeFaults,
  cutFaults,
  fault,
  focusFaults,
  fontFaults,
  outsideFaults,
  scrollFaults,
  touchFaults,
} from './faults.mjs';
import { pictureHeight, pictureName } from './job.mjs';
import { audit, inspect } from './probe.mjs';

/** The script of axe-core, to be put into the page. */
export function loadAxe() {
  return readFileSync(createRequire(import.meta.url).resolve('axe-core/axe.min.js'), 'utf8');
}

/** Keeps the page on its own site: a request to another site is stopped and its origin is remembered. */
export function blockOutside(baseUrl, origins, extensionUrl) {
  const own = [baseUrl, extensionUrl].filter((url) => url !== undefined).map((url) => new URL(url).origin);
  return (route) => {
    const { origin } = new URL(route.request().url());
    if (own.includes(origin)) {
      return route.continue();
    }
    origins.add(origin);
    return route.abort('blockedbyclient');
  };
}

/** The line of a failed comparison that says what differs. */
export function pictureDetail(message) {
  const lines = stripVTControlCharacters(message)
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line !== '');
  return lines.find((line) => /pixel|image/i.test(line)) ?? lines[0] ?? 'it differs';
}

async function compare({ page, expect, name }) {
  try {
    await expect(page).toHaveScreenshot(name, { fullPage: true, scale: 'device' });
    return [];
  } catch (error) {
    return [fault('picture', `picture ${name} differs: ${pictureDetail(error.message)}`)];
  }
}

async function pictureFaults({ page, expect, view, config, job }) {
  const name = pictureName(view.code, config);
  if (name === null) {
    return [];
  }
  if (!existsSync(path.join(job.pictures, name))) {
    return [fault('note', `no picture ${name}, not compared`)];
  }
  // The app is as high as its window, so the window gets the height of the picture, then its own again.
  await page.setViewportSize({ width: config[0], height: pictureHeight(job.pictures, view.code, config) });
  const found = await compare({ page, expect, name });
  await page.setViewportSize({ width: config[0], height: config[1] });
  return found;
}

/**
 * Opens one view at one size and returns what is wrong with it. The picture is taken first, while
 * nothing has touched the page; the focus is moved last.
 */
export async function checkView(context) {
  const { page, view, config, job, axeSource } = context;
  const outside = new Set();
  await page.route('**/*', blockOutside(job.baseUrl, outside, job.extension?.baseUrl));
  const address = view.host === 'extension' ? new URL(view.path, job.extension.baseUrl).href : view.path;
  const response = await page.goto(address, { waitUntil: 'networkidle' });
  if (response === null || !response.ok()) {
    const status = response === null ? 'nothing' : response.status();
    return [fault('address', `address ${view.path} answered ${status}`)];
  }
  if (view.ready !== undefined) {
    await page.locator(view.ready).first().waitFor();
  }
  await page.evaluate('document.fonts.ready');
  const doc = await page.evaluateHandle('document');
  const pictures = await pictureFaults(context);
  await page.addScriptTag({ content: axeSource });
  const violations = await page.evaluate(audit, doc);
  const found = await page.evaluate(inspect, doc);
  return [
    ...pictures,
    ...scrollFaults(found),
    ...cutFaults(found),
    ...touchFaults(found, config),
    ...fontFaults(found),
    ...axeFaults(violations),
    ...focusFaults(found),
    ...outsideFaults(outside),
  ];
}
