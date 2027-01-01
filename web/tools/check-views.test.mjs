// The cases of XDWL-204, run on the program itself: node web/tools/check-views.mjs.
// The pages come from test-support; nothing leaves 127.0.0.1.
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { realDeps, run } from './check-views/cli.mjs';
import { freePort } from './check-views/runner.mjs';
import { serve } from './test-support/app.mjs';
import { PICTURE_CONFIGS, runCli, takePictures, writeViews } from './test-support/cli.mjs';
import { approved, cut, faulty, moved, plain } from './test-support/pages.mjs';

const LONG = { timeout: 240_000 };

describe('check-views.mjs', () => {
  let root;
  let app;

  before(async () => {
    root = await mkdtemp(path.join(os.tmpdir(), 'xdl-check-views-test-'));
    app = await serve(
      new Map([
        ['/approved', approved()],
        ['/moved', moved()],
        ['/cut', cut()],
        ['/plain', plain()],
        ['/faulty', faulty()],
      ]),
    );
  });

  after(async () => {
    await app.close();
    await rm(root, { recursive: true, force: true });
  });

  /** One run of the program against the pages of this test. */
  async function check(name, addresses, codes, pictures = 'none') {
    const dir = path.join(root, name);
    const views = await writeViews(dir, addresses);
    const args = [...codes, '--url', app.url, '--views', views, '--pictures', path.join(dir, pictures)];
    return runCli(args, dir);
  }

  it('AC1: a label cut at 360 px is named with its view, 360x740 and the label, and the run ends with 1', LONG, async () => {
    const run = await check('ac1', { V13: '/cut' }, ['V13']);
    assert.equal(run.code, 1);
    assert.match(run.output, /^V13 360x740 dark en: cut text "Tải về tệp này"$/m);
    assert.doesNotMatch(run.output, /^V13 (390x844|820x1000|1440x900)/m);
  });

  it('AC2: a button of V13 moved by 20 px ends with 1 and names V13-desktop.png', LONG, async () => {
    const dir = path.join(root, 'ac2');
    await takePictures({ url: `${app.url}/approved`, code: 'V13', configs: PICTURE_CONFIGS.slice(0, 1), dir: path.join(dir, 'pictures') });
    const run = await check('ac2', { V13: '/moved' }, ['V13'], 'pictures');
    assert.equal(run.code, 1);
    assert.match(run.output, /^V13 1440x900 light vi: picture V13-desktop\.png differs/m);
    assert.equal(run.output.split('\n').filter((line) => /^V13 \d+x\d+ /.test(line)).length, 1);
  });

  it('AC3: approved views end with 0; a view without pictures is only noted', LONG, async () => {
    const dir = path.join(root, 'ac3');
    await takePictures({ url: `${app.url}/approved`, code: 'V13', configs: PICTURE_CONFIGS, dir: path.join(dir, 'pictures') });
    const run = await check('ac3', { V13: '/approved', V15: '/plain' }, [], 'pictures');
    assert.equal(run.code, 0, run.output);
    assert.match(run.output, /^V15: no picture V15-desktop\.png, not compared$/m);
    assert.match(run.output, /^check-views: ok, 2 views in 6 sizes$/m);
    assert.doesNotMatch(run.output, /^V13 /m);
  });

  it('names every kind of fault with its view and size', LONG, async () => {
    const run = await check('kinds', { V21: '/faulty' }, ['V21']);
    assert.equal(run.code, 1);
    assert.match(run.output, /^V21 390x844 light vi: touch area 30x30 px, 44 needed: "x"$/m);
    assert.match(run.output, /^V21 1440x900 light vi: the page is \d+ px wide in a window of 1440 px$/m);
    assert.match(run.output, /^V21 1440x900 light vi: axe image-alt x1: /m);
    assert.match(run.output, /^V21 1440x900 light vi: axe color-contrast x1: /m);
    assert.match(run.output, /^V21 1440x900 light vi: focus not visible on "Quiet"$/m);
    assert.match(run.output, /^V21 1440x900 light vi: blocked a request to https:\/\/fonts\.example\.invalid$/m);
    assert.match(run.output, /^V21 1440x900 light vi: font not loaded: Broken$/m);
    assert.doesNotMatch(run.output, /^V21 1440x900 light vi: touch area/m);
  });

  it('an address that does not answer is a fault of its view', LONG, async () => {
    const run = await check('missing', { V77: '/nowhere' }, ['V77']);
    assert.equal(run.code, 1);
    assert.match(run.output, /^V77 1440x900 light vi: address \/nowhere answered 404$/m);
  });

  it('a wrong call ends with 2 and says what is wrong', LONG, async () => {
    const dir = path.join(root, 'usage');
    const views = await writeViews(dir, { V13: '/approved' });
    const cases = [
      [['--bogus'], /unknown option --bogus/],
      [['abc'], /abc is not a view code/],
      [['V99', '--views', views], /unknown view V99/],
      [['--url'], /--url needs a value/],
      [['--url', 'http://example.com'], /only an address on this computer/],
    ];
    for (const [args, message] of cases) {
      const run = await runCli(args, dir);
      assert.equal(run.code, 2, args.join(' '));
      assert.match(run.output, message);
    }
  });

  it('--help prints the usage and ends with 0', LONG, async () => {
    const run = await runCli(['--help'], root);
    assert.equal(run.code, 0);
    assert.match(run.output, /node web\/tools\/check-views\.mjs \[V13 V15 \.\.\.\]/);
  });

  it('starts the app, waits until it answers, checks it and stops it', LONG, async () => {
    const dir = path.join(root, 'start');
    const views = await writeViews(dir, { V13: '/approved' });
    const port = await freePort();
    const server = path.join(import.meta.dirname, 'test-support', 'server.mjs');
    const lines = [];
    const io = { out: (line) => lines.push(line), err: (line) => lines.push(line) };
    const deps = { ...realDeps(), tmp: dir, freePort: async () => port, appCommand: () => `"${process.execPath}" "${server}" ${port}` };
    const sizes = [[1440, 900, 'light', 'vi'], [390, 844, 'dark', 'en']];
    const argv = ['V13', '--views', views, '--pictures', path.join(dir, 'none')];
    const code = await run({ argv, configs: sizes, root: path.resolve(import.meta.dirname, '..', '..'), io, deps });
    assert.equal(code, 0, lines.join('\n'));
    assert.ok(lines.includes('check-views: ok, 1 view in 2 sizes'));
    const gone = await new Promise((resolve) => {
      const socket = net.connect(port, '127.0.0.1');
      socket.once('connect', () => {
        socket.destroy();
        resolve(false);
      });
      socket.once('error', () => resolve(true));
    });
    assert.equal(gone, true, 'the app is still running');
  });

  it('starts the preview of the extension for a view of the extension, checks it and stops it', LONG, async () => {
    const dir = path.join(root, 'extension');
    await mkdir(dir, { recursive: true });
    const views = path.join(dir, 'views.json');
    await writeFile(views, JSON.stringify({ V69: { path: '/approved', host: 'extension' } }));
    const port = await freePort();
    const server = path.join(import.meta.dirname, 'test-support', 'server.mjs');
    const lines = [];
    const io = { out: (line) => lines.push(line), err: (line) => lines.push(line) };
    const deps = { ...realDeps(), tmp: dir, freePort: async () => port, extensionCommand: () => `"${process.execPath}" "${server}" ${port}` };
    const argv = ['V69', '--views', views, '--pictures', path.join(dir, 'none')];
    const code = await run({ argv, configs: [[1440, 900, 'light', 'vi']], root: path.resolve(import.meta.dirname, '..', '..'), io, deps });
    assert.equal(code, 0, lines.join('\n'));
    assert.ok(lines.includes('check-views: ok, 1 view in 1 size'));
  });

  it('AC1: V66, the media popup of the extension, opens with its sample data and has no fault at any of the sizes', LONG, async () => {
    const run = await runCli(['V66'], root);
    assert.equal(run.code, 0, run.output);
    assert.match(run.output, /^V66: no picture V66-desktop\.png, not compared$/m);
    assert.match(run.output, /^check-views: ok, 1 view in 6 sizes$/m);
    assert.doesNotMatch(run.output, /axe/);
  });

  it('AC1: V67, the video player button of the extension, opens with its sample data and has no fault at any of the sizes', LONG, async () => {
    const run = await runCli(['V67'], root);
    assert.equal(run.code, 0, run.output);
    assert.match(run.output, /^V67: no picture V67-desktop\.png, not compared$/m);
    assert.match(run.output, /^check-views: ok, 1 view in 6 sizes$/m);
    assert.doesNotMatch(run.output, /axe/);
  });

  it('AC1: V69, the popup of the extension, opens with its sample data and has no fault at any of the sizes', LONG, async () => {
    const run = await runCli(['V69'], root);
    assert.equal(run.code, 0, run.output);
    assert.match(run.output, /^V69: no picture V69-desktop\.png, not compared$/m);
    assert.match(run.output, /^check-views: ok, 1 view in 6 sizes$/m);
    assert.doesNotMatch(run.output, /axe/);
  });

  it('keeps the sizes of the ticket', async () => {
    const source = await readFile(path.join(import.meta.dirname, 'check-views.mjs'), 'utf8');
    const tickets = "[[1440,900,'light','vi'],[1440,900,'dark','en'],[390,844,'light','vi'],[390,844,'dark','en'],[360,740,'dark','en'],[820,1000,'light','vi']]";
    assert.ok(source.replace(/\s+/g, '').includes(`constconfigs=${tickets}`));
  });
});
