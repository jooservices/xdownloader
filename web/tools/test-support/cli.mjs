import { spawn } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { chromium } from '@playwright/test';
import { contextOptions, pictureName } from '../check-views/job.mjs';

const ENTRY = path.join(import.meta.dirname, '..', 'check-views.mjs');
const ROOT = path.join(import.meta.dirname, '..', '..', '..');

/** The four sizes of check-views.mjs that have pictures. */
export const PICTURE_CONFIGS = [
  [1440, 900, 'light', 'vi'],
  [1440, 900, 'dark', 'en'],
  [390, 844, 'light', 'vi'],
  [390, 844, 'dark', 'en'],
];

/** Runs check-views.mjs as a program; the temporary files of the run go below `scratch`. */
export function runCli(args, scratch) {
  return new Promise((resolve) => {
    const env = { ...process.env, TMPDIR: scratch, TEMP: scratch, TMP: scratch };
    const child = spawn(process.execPath, [ENTRY, ...args], {
      cwd: ROOT,
      env,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let output = '';
    child.stdout.on('data', (chunk) => (output += chunk));
    child.stderr.on('data', (chunk) => (output += chunk));
    child.on('close', (code) => resolve({ code, output }));
  });
}

/** Writes a table of views (code to address) and returns the file. */
export async function writeViews(dir, addresses) {
  const table = {};
  for (const [code, address] of Object.entries(addresses)) {
    table[code] = { path: address };
  }
  await mkdir(dir, { recursive: true });
  const file = path.join(dir, 'views.json');
  await writeFile(file, JSON.stringify(table));
  return file;
}

/** Takes the pictures of one address at the given sizes, named as the script expects them. */
export async function takePictures({ url, code, configs, dir }) {
  await mkdir(dir, { recursive: true });
  const browser = await chromium.launch();
  try {
    for (const config of configs) {
      const context = await browser.newContext(contextOptions(config));
      const page = await context.newPage();
      await page.goto(url, { waitUntil: 'networkidle' });
      await page.evaluate('document.fonts.ready');
      const file = path.join(dir, pictureName(code, config));
      await page.screenshot({ path: file, animations: 'disabled', caret: 'hide' });
      await context.close();
    }
  } finally {
    await browser.close();
  }
}
