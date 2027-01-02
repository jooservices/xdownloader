import assert from 'node:assert/strict';
import { access, mkdtemp, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { run } from './cli.mjs';
import { appCommand, extensionCommand, JOB_ENV } from './job.mjs';
import { USAGE } from './options.mjs';
import { readReport } from './runner.mjs';

const configs = [
  [1440, 900, 'light', 'vi'],
  [360, 740, 'dark', 'en'],
];
const PASSING = { errors: [], suites: [{ title: 'f', suites: [{ title: 'V13', specs: [{ tests: [{ status: 'expected', annotations: [], results: [{ errors: [] }] }] }] }] }] };
const FAILING = {
  errors: [],
  suites: [{ title: 'f', specs: [{ tests: [{ status: 'unexpected', annotations: [{ type: 'fault', description: 'V13 360x740 dark en: cut text "A"' }], results: [{ errors: [] }] }] }] }],
};

describe('run', () => {
  let tmp;
  const root = path.resolve(import.meta.dirname, '..', '..', '..').replaceAll('\\', '/');

  before(async () => {
    tmp = await mkdtemp(path.join(os.tmpdir(), 'xdl-cli-test-'));
  });

  after(async () => {
    await rm(tmp, { recursive: true, force: true });
  });

  /** A runner that writes the given report where the job says and answers like Playwright would. */
  function fakeDeps({ report = PASSING, ports = [4321], thrown = null } = {}) {
    const calls = [];
    const deps = {
      tmp,
      appCommand,
      extensionCommand,
      env: { KEEP: 'yes' },
      freePort: async () => ports.shift(),
      spawnRunner: async (call) => {
        calls.push(call);
        if (thrown !== null) {
          throw thrown;
        }
        const job = JSON.parse(call.env[JOB_ENV]);
        if (report !== null) {
          await writeFile(job.report, JSON.stringify(report));
        }
        return { code: report === PASSING ? 0 : 1, signal: null, output: 'runner output' };
      },
      readReport,
    };
    return { deps, calls };
  }

  function sink() {
    const lines = { out: [], err: [] };
    return { lines, io: { out: (line) => lines.out.push(line), err: (line) => lines.err.push(line) } };
  }

  async function start(argv, extra = {}) {
    const { deps, calls } = fakeDeps(extra);
    const { io, lines } = sink();
    const code = await run({ argv, configs, root, io, deps });
    return { code, lines, calls, job: calls.length > 0 ? JSON.parse(calls[0].env[JOB_ENV]) : null };
  }

  async function exists(file) {
    return access(file).then(() => true, () => false);
  }

  it('prints the usage for --help and ends with 0 without starting anything', async () => {
    const { code, lines, calls } = await start(['--help']);
    assert.equal(code, 0);
    assert.deepEqual(lines.out, [USAGE]);
    assert.equal(calls.length, 0);
  });

  it('says what is wrong with the call and ends with 2', async () => {
    const { code, lines, calls } = await start(['--bogus']);
    assert.equal(code, 2);
    assert.deepEqual(lines.err, ['unknown option --bogus', USAGE]);
    assert.equal(calls.length, 0);
  });

  it('names an unknown view and ends with 2', async () => {
    const { code, lines } = await start(['V99']);
    assert.equal(code, 2);
    assert.match(lines.err[0], /unknown view V99/);
  });

  it('does not hide a fault of the program itself', async () => {
    await assert.rejects(start(['V13'], { thrown: new Error('boom') }), /boom/);
  });

  it('starts Playwright with the job and ends with 0 when all passes, leaving no files', async () => {
    const { code, lines, calls, job } = await start(['V13', '--url', 'http://127.0.0.1:5173/some/path']);
    assert.equal(code, 0);
    assert.deepEqual(lines.out, ['check-views: ok, 1 view in 2 sizes']);
    assert.deepEqual(lines.err, []);
    assert.equal(calls[0].file, process.execPath);
    assert.match(calls[0].args[0].replaceAll('\\', '/'), /@playwright\/test\/cli\.js$/);
    assert.deepEqual(calls[0].args.slice(1, 3), ['test', '--config']);
    assert.match(calls[0].args[3].replaceAll('\\', '/'), /web\/tools\/check-views\/playwright\.config\.mjs$/);
    assert.equal(calls[0].cwd, root);
    assert.equal(calls[0].env.KEEP, 'yes');
    assert.equal(job.baseUrl, 'http://127.0.0.1:5173');
    assert.equal(job.app, null);
    assert.deepEqual(job.configs, configs);
    assert.deepEqual(job.views, [{ code: 'V13', path: '/downloads' }]);
    assert.equal(await exists(job.runDir), false);
  });

  it('starts the app with the sample data on a free port when no address is given', async () => {
    const { job } = await start(['V13'], { ports: [4567] });
    assert.equal(job.baseUrl, 'http://127.0.0.1:4567');
    assert.deepEqual(job.app, { command: appCommand(4567), cwd: root });
  });

  it('starts no preview of the extension for views of the app', async () => {
    const { job } = await start(['V13'], { ports: [4567] });
    assert.equal(job.extension, null);
  });

  it('starts only the preview of the extension for a view of the extension, on its own port', async () => {
    const { job } = await start(['V69'], { ports: [4568] });
    assert.equal(job.app, null);
    assert.equal(job.baseUrl, 'http://127.0.0.1:4568');
    assert.deepEqual(job.extension, { baseUrl: 'http://127.0.0.1:4568', command: extensionCommand(4568), cwd: root });
  });

  it('starts the app and the preview together for views of both, and keeps a given address for the app', async () => {
    const both = await start(['V13', 'V69'], { ports: [4567, 4568] });
    assert.equal(both.job.baseUrl, 'http://127.0.0.1:4567');
    assert.equal(both.job.extension.baseUrl, 'http://127.0.0.1:4568');
    const given = await start(['V13', 'V69', '--url', 'http://127.0.0.1:5173'], { ports: [4568] });
    assert.equal(given.job.app, null);
    assert.equal(given.job.baseUrl, 'http://127.0.0.1:5173');
    assert.equal(given.job.extension.baseUrl, 'http://127.0.0.1:4568');
  });

  it('looks for the pictures in docs/design unless told otherwise', async () => {
    const { job } = await start(['V13']);
    assert.equal(job.pictures, `${root}/docs/design`);
    const other = await start(['V13', '--pictures', path.join(tmp, 'pics')]);
    assert.equal(other.job.pictures, path.join(tmp, 'pics').replaceAll('\\', '/'));
  });

  it('checks every view of the table when none is named', async () => {
    const { job } = await start([]);
    assert.deepEqual(job.views.map((view) => view.code), ['V02', 'V05', 'V08', 'V10', 'V13', 'V14', 'V15', 'V16', 'V17', 'V18', 'V19', 'V20', 'V21', 'V22', 'V23', 'V24', 'V26', 'V27', 'V28', 'V29', 'V30', 'V35', 'V38', 'V39', 'V47', 'V48', 'V49', 'V50', 'V65', 'V66', 'V67', 'V69']);
  });

  it('takes a table of views of its own', async () => {
    const table = path.join(tmp, 'views.json');
    await writeFile(table, '{"V77":{"path":"/seventy-seven"}}');
    const { job } = await start(['--views', table]);
    assert.deepEqual(job.views, [{ code: 'V77', path: '/seventy-seven' }]);
  });

  it('prints notes and faults, then the problems of the run on the error stream, and ends with 1', async () => {
    const { code, lines, job } = await start(['V13', '--url', 'http://127.0.0.1:5173'], { report: FAILING });
    assert.equal(code, 1);
    assert.deepEqual(lines.out.slice(0, 2), ['V13 360x740 dark en: cut text "A"', 'check-views: 1 fault in 1 view']);
    assert.equal(lines.out[2], `the report and the images of the differences: ${job.runDir}`);
    assert.deepEqual(lines.err, []);
    assert.equal(await exists(job.runDir), true);
  });

  it('prints the problem when the runner wrote no report, and ends with 1', async () => {
    const { code, lines } = await start(['V13', '--url', 'http://127.0.0.1:5173'], { report: null });
    assert.equal(code, 1);
    assert.match(lines.err[0], /no report was written; the runner ended with 1/);
    assert.equal(lines.err.at(-1), 'runner output');
    assert.equal(lines.out[0], 'check-views: the checks could not be finished');
  });
});
