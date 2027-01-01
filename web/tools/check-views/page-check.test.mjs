import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { fault } from './faults.mjs';
import { blockOutside, checkView, loadAxe, pictureDetail } from './page-check.mjs';
import { audit, inspect } from './probe.mjs';

const desktop = [1440, 900, 'light', 'vi'];
const small = [360, 740, 'dark', 'en'];
const view = { code: 'V13', path: '/downloads' };

const CLEAN = { page: { width: 1440, window: 1440 }, wide: [], fonts: [], controls: [], stops: [] };

/** The start of a PNG file with a size. */
function header(width, height) {
  const bytes = Buffer.alloc(24);
  bytes.writeUInt32BE(width, 16);
  bytes.writeUInt32BE(height, 20);
  return bytes;
}

describe('page-check', () => {
  let pictures;

  before(async () => {
    pictures = await mkdtemp(path.join(os.tmpdir(), 'xdl-page-check-test-'));
    await writeFile(path.join(pictures, 'V13-desktop.png'), header(1440, 1800));
  });

  after(async () => {
    await rm(pictures, { recursive: true, force: true });
  });

  /** A page that answers like the browser would; `seen` lists what was asked of it. */
  function fakePage({ status = 200, answer = CLEAN, violations = [], outside = [] } = {}) {
    const seen = [];
    const page = {
      seen,
      route: async (pattern, handler) => {
        seen.push(['route', pattern]);
        for (const url of outside) {
          await handler({ request: () => ({ url: () => url }), continue: () => 0, abort: () => 0 });
        }
      },
      setViewportSize: async (size) => seen.push(['size', size]),
      goto: async (address, options) => {
        seen.push(['goto', address, options]);
        return status === null ? null : { ok: () => status < 400, status: () => status };
      },
      locator: (selector) => ({ first: () => ({ waitFor: async () => seen.push(['wait', selector]) }) }),
      evaluate: async (job, argument) => {
        seen.push(['evaluate', typeof job === 'string' ? job : job.name]);
        if (job === inspect) {
          return answer;
        }
        return job === audit ? violations : undefined;
      },
      evaluateHandle: async (text) => ({ document: text, argument: 'handle' }),
      addScriptTag: async (options) => seen.push(['script', options.content]),
    };
    return page;
  }

  function fakeExpect({ differs = null } = {}) {
    const asked = [];
    const shots = [];
    const expect = (page) => ({
      toHaveScreenshot: async (name, options) => {
        asked.push(name);
        shots.push(options);
        if (differs !== null) {
          throw new Error(differs);
        }
      },
    });
    expect.asked = asked;
    expect.options = shots;
    return expect;
  }

  function context(page, extra = {}) {
    return { page, expect: fakeExpect(), view, config: desktop, job: { baseUrl: 'http://127.0.0.1:1', pictures }, axeSource: 'AXE', ...extra };
  }

  it('opens the address and waits until the network is quiet and the fonts are there', async () => {
    const page = fakePage();
    await checkView(context(page));
    assert.deepEqual(page.seen.slice(0, 3), [
      ['route', '**/*'],
      ['goto', '/downloads', { waitUntil: 'networkidle' }],
      ['evaluate', 'document.fonts.ready'],
    ]);
  });

  it('opens a view of the extension at the address of its preview and lets that address through', async () => {
    const page = fakePage();
    const job = { baseUrl: 'http://127.0.0.1:1', extension: { baseUrl: 'http://127.0.0.1:2' }, pictures };
    await checkView(context(page, { job, view: { code: 'V69', path: '/popup.html', host: 'extension' } }));
    assert.deepEqual(page.seen[1], ['goto', 'http://127.0.0.1:2/popup.html', { waitUntil: 'networkidle' }]);
  });

  it('waits for the element a view says marks it ready', async () => {
    const page = fakePage();
    await checkView(context(page, { view: { ...view, ready: '[role=grid]' } }));
    assert.ok(page.seen.some(([kind, selector]) => kind === 'wait' && selector === '[role=grid]'));
  });

  it('finds nothing in a clean page', async () => {
    assert.deepEqual(await checkView(context(fakePage())), []);
  });

  it('reports an address that does not answer and goes no further', async () => {
    const page = fakePage({ status: 404 });
    assert.deepEqual(await checkView(context(page)), [fault('address', 'address /downloads answered 404')]);
    assert.equal(page.seen.filter(([kind]) => kind === 'evaluate').length, 0);
  });

  it('reports a page that gives no answer at all', async () => {
    assert.deepEqual(await checkView(context(fakePage({ status: null }))), [
      fault('address', 'address /downloads answered nothing'),
    ]);
  });

  it('collects the faults of every check, in the order of the steps', async () => {
    const answer = {
      page: { width: 500, window: 390 },
      wide: [],
      fonts: ['Broken'],
      controls: [{ name: 'Lưu', width: 30, height: 30, cut: ['Lưu'] }],
      stops: [{ name: 'Quiet', indicator: false }],
    };
    const violations = [{ id: 'image-alt', count: 1, html: '<img>' }];
    const page = fakePage({ answer, violations, outside: ['https://fonts.example.invalid/css?x=1'] });
    const faults = await checkView(context(page, { config: small }));
    assert.deepEqual(
      faults.map((item) => item.kind),
      ['scroll', 'cut', 'touch', 'font', 'axe', 'focus', 'outside'],
    );
    assert.deepEqual(faults.at(-1), fault('outside', 'blocked a request to https://fonts.example.invalid'));
    assert.ok(page.seen.some(([kind, content]) => kind === 'script' && content === 'AXE'));
  });

  it('has no picture for a size without one', async () => {
    const expect = fakeExpect();
    assert.deepEqual(await checkView(context(fakePage(), { config: small, expect })), []);
    assert.deepEqual(expect.asked, []);
  });

  it('only notes a picture that is not there', async () => {
    const expect = fakeExpect();
    const found = await checkView(context(fakePage(), { config: [1440, 900, 'dark', 'en'], expect }));
    assert.deepEqual(found, [fault('note', 'no picture V13-desktop-dark.png, not compared')]);
    assert.deepEqual(expect.asked, []);
  });

  it('compares the view with its picture', async () => {
    const expect = fakeExpect();
    assert.deepEqual(await checkView(context(fakePage(), { expect })), []);
    assert.deepEqual(expect.asked, ['V13-desktop.png']);
  });

  it('gives the window the height of the picture for the comparison, then its own height again', async () => {
    const page = fakePage();
    await checkView(context(page));
    assert.deepEqual(page.seen.filter(([kind]) => kind === 'size'), [
      ['size', { width: 1440, height: 1800 }],
      ['size', { width: 1440, height: 900 }],
    ]);
  });

  it('puts the window back also when the comparison fails', async () => {
    const page = fakePage();
    await checkView(context(page, { expect: fakeExpect({ differs: 'x' }) }));
    assert.equal(page.seen.filter(([kind]) => kind === 'size').length, 2);
  });

  it('takes the whole page at the scale of the screen, as the pictures were drawn', async () => {
    const expect = fakeExpect();
    await checkView(context(fakePage(), { expect }));
    assert.deepEqual(expect.options, [{ fullPage: true, scale: 'device' }]);
  });

  it('names the picture and what differs when the comparison fails', async () => {
    const expect = fakeExpect({ differs: 'Error: expect(page).toHaveScreenshot(expected)\n\n  18000 pixels (ratio 0.02 of all image pixels) are different.' });
    assert.deepEqual(await checkView(context(fakePage(), { expect })), [
      fault('picture', 'picture V13-desktop.png differs: 18000 pixels (ratio 0.02 of all image pixels) are different.'),
    ]);
  });

  it('takes the picture before it touches the page', async () => {
    const page = fakePage();
    const order = [];
    const expect = () => ({ toHaveScreenshot: async () => order.push('picture') });
    const original = page.evaluate;
    page.evaluate = async (job, argument) => {
      order.push(typeof job === 'string' ? job : job.name);
      return original(job, argument);
    };
    await checkView(context(page, { expect }));
    assert.deepEqual(order, ['document.fonts.ready', 'picture', 'audit', 'inspect']);
  });
});

describe('blockOutside', () => {
  function route(url) {
    const done = [];
    return {
      done,
      request: () => ({ url: () => url }),
      continue: () => done.push('continue'),
      abort: (reason) => done.push(`abort ${reason}`),
    };
  }

  it('lets the own site through', () => {
    const origins = new Set();
    const one = route('http://127.0.0.1:4173/assets/app.js');
    blockOutside('http://127.0.0.1:4173', origins)(one);
    assert.deepEqual(one.done, ['continue']);
    assert.equal(origins.size, 0);
  });

  it('lets a second own site through, the preview of the extension', () => {
    const origins = new Set();
    const one = route('http://127.0.0.1:4174/popup-preview.js');
    blockOutside('http://127.0.0.1:4173', origins, 'http://127.0.0.1:4174')(one);
    assert.deepEqual(one.done, ['continue']);
    const none = route('http://127.0.0.1:4175/x');
    blockOutside('http://127.0.0.1:4173', origins, undefined)(none);
    assert.deepEqual(none.done, ['abort blockedbyclient']);
  });

  it('stops every other site and remembers where it was', () => {
    const origins = new Set();
    const one = route('https://fonts.googleapis.com/css2?family=IBM+Plex+Sans');
    const other = route('http://127.0.0.1:17480/api/v1/downloads');
    const guard = blockOutside('http://127.0.0.1:4173', origins);
    guard(one);
    guard(other);
    assert.deepEqual(one.done, ['abort blockedbyclient']);
    assert.deepEqual(other.done, ['abort blockedbyclient']);
    assert.deepEqual([...origins], ['https://fonts.googleapis.com', 'http://127.0.0.1:17480']);
  });
});

describe('pictureDetail', () => {
  it('takes the line that says how many pixels differ', () => {
    const message = '\u001b[2mexpect(page)\u001b[22m.toHaveScreenshot\n\n  \u001b[31m12 pixels\u001b[39m (ratio 0.01) are different.\n  Snapshot: x.png';
    assert.equal(pictureDetail(message), '12 pixels (ratio 0.01) are different.');
  });

  it('takes the line about the size of the image', () => {
    assert.equal(pictureDetail('Error: x\n\nExpected an image 2880px by 1800px, received 1440px by 900px.'), 'Expected an image 2880px by 1800px, received 1440px by 900px.');
  });

  it('takes the first line when none says more', () => {
    assert.equal(pictureDetail('Timeout 5000ms exceeded.\nCall log: ...'), 'Timeout 5000ms exceeded.');
  });

  it('has a word for an empty message', () => {
    assert.equal(pictureDetail(''), 'it differs');
  });
});

describe('loadAxe', () => {
  it('reads the script of axe-core', () => {
    assert.match(loadAxe(), /axe\.run|axe-core/);
  });
});
