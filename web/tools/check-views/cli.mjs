import { mkdtemp, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { appCommand, extensionCommand, JOB_ENV, toPosix } from './job.mjs';
import { parseArgs, UsageError, USAGE } from './options.mjs';
import { summarize } from './report.mjs';
import { freePort, playwrightCli, readReport, spawnRunner } from './runner.mjs';
import { DEFAULT_VIEWS, loadViews, selectViews } from './views.mjs';

const CONSOLE = {
  out: (line) => console.log(line),
  err: (line) => console.error(line),
};

/** What the program needs from the machine; the tests replace single parts. */
export function realDeps() {
  return { freePort, spawnRunner, readReport, appCommand, extensionCommand, env: process.env, tmp: os.tmpdir() };
}

/** Where the app is: the one the caller started, or one that Playwright starts on a free port. Nothing where only views of the extension are checked. */
async function whereIsTheApp(args, root, deps, views) {
  if (args.url !== null) {
    return { baseUrl: new URL(args.url).origin, app: null };
  }
  if (views.every((view) => view.host === 'extension')) {
    return { baseUrl: null, app: null };
  }
  const port = await deps.freePort();
  return { baseUrl: `http://127.0.0.1:${port}`, app: { command: deps.appCommand(port), cwd: toPosix(root) } };
}

/** The preview of the extension, started by Playwright on a free port, when a view of the extension is checked. */
async function whereIsTheExtension(root, deps, views) {
  if (views.every((view) => view.host !== 'extension')) {
    return null;
  }
  const port = await deps.freePort();
  return { baseUrl: `http://127.0.0.1:${port}`, command: deps.extensionCommand(port), cwd: toPosix(root) };
}

async function check(args, { root, configs, io, deps }) {
  const views = selectViews(await loadViews(args.views ?? DEFAULT_VIEWS), args.codes);
  const runDir = toPosix(await mkdtemp(path.join(deps.tmp, 'xdl-check-views-')));
  const job = {
    configs,
    views,
    pictures: toPosix(path.resolve(args.pictures ?? path.join(root, 'docs', 'design'))),
    ...(await whereIsTheApp(args, root, deps, views)),
    extension: await whereIsTheExtension(root, deps, views),
    runDir,
    report: `${runDir}/report.json`,
  };
  job.baseUrl ??= job.extension.baseUrl;
  const run = await deps.spawnRunner({
    file: process.execPath,
    args: [playwrightCli(), 'test', '--config', path.join(import.meta.dirname, 'playwright.config.mjs')],
    env: { ...deps.env, [JOB_ENV]: JSON.stringify(job) },
    cwd: root,
  });
  const found = summarize(await deps.readReport(job.report), run, { views: views.length, sizes: configs.length });
  for (const line of [...found.notes, ...found.faults]) {
    io.out(line);
  }
  for (const line of found.problems) {
    io.err(line);
  }
  io.out(found.summary);
  if (!found.ok) {
    io.out(`the report and the images of the differences: ${runDir}`);
    return 1;
  }
  await rm(runDir, { recursive: true, force: true });
  return 0;
}

/**
 * node web/tools/check-views.mjs [V13 V15 ...]: opens the views at every size, prints each fault with
 * its view, size and text, and returns the exit code: 0 ok, 1 a fault, 2 a wrong call.
 */
export async function run({ argv, configs, root, io = CONSOLE, deps = realDeps() }) {
  try {
    const args = parseArgs(argv);
    if (args.help) {
      io.out(USAGE);
      return 0;
    }
    return await check(args, { root, configs, io, deps });
  } catch (error) {
    if (!(error instanceof UsageError)) {
      throw error;
    }
    io.err(error.message);
    io.err(USAGE);
    return 2;
  }
}
