import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import { fault } from './faults.mjs';
import { registerTests, reportFaults } from './register.mjs';

const desktop = [1440, 900, 'light', 'vi'];
const small = [360, 740, 'dark', 'en'];

/** A stand-in for the `test` of Playwright: it runs the blocks at once and keeps what happens. */
function fakeTest() {
  const events = [];
  const bodies = [];
  const test = (title, body) => {
    events.push(['test', title]);
    bodies.push(body);
  };
  test.describe = (title, block) => {
    events.push(['describe', title]);
    block();
  };
  test.use = (options) => events.push(['use', options]);
  return { test, events, bodies };
}

describe('registerTests', () => {
  it('makes one test of every view at every size, grouped by view and then by size', () => {
    const { test, events } = fakeTest();
    const job = { views: [{ code: 'V13' }, { code: 'V15' }], configs: [desktop, small], pictures: 'nowhere' };
    registerTests({ test, expect: 0 }, job, { checkView: async () => [], axeSource: '' });
    assert.deepEqual(
      events.filter(([kind]) => kind !== 'use'),
      [
        ['describe', 'V13'],
        ['describe', '1440x900 light vi'],
        ['test', 'check'],
        ['describe', '360x740 dark en'],
        ['test', 'check'],
        ['describe', 'V15'],
        ['describe', '1440x900 light vi'],
        ['test', 'check'],
        ['describe', '360x740 dark en'],
        ['test', 'check'],
      ],
    );
  });

  it('sets the browser to the size, theme and language before the test', () => {
    const { test, events } = fakeTest();
    registerTests({ test, expect: 0 }, { views: [{ code: 'V13' }], configs: [small], pictures: 'nowhere' }, { checkView: async () => [], axeSource: '' });
    const at = events.findIndex(([kind]) => kind === 'use');
    assert.equal(events[at][1].viewport.width, 360);
    assert.equal(events[at][1].colorScheme, 'dark');
    assert.equal(events[at][1].locale, 'en');
    assert.ok(at < events.findIndex(([kind]) => kind === 'test'));
  });

  it('sets the scale of the browser to the scale of the picture of the view', async () => {
    const pictures = await mkdtemp(path.join(os.tmpdir(), 'xdl-register-test-'));
    try {
      const header = Buffer.alloc(24);
      header.writeUInt32BE(2880, 16);
      await writeFile(path.join(pictures, 'V13-desktop.png'), header);
      const { test, events } = fakeTest();
      const job = { views: [{ code: 'V13' }, { code: 'V15' }], configs: [desktop], pictures };
      registerTests({ test, expect: 0 }, job, { checkView: async () => [], axeSource: '' });
      const scales = events.filter(([kind]) => kind === 'use').map(([, options]) => options.deviceScaleFactor);
      assert.deepEqual(scales, [2, 1]);
    } finally {
      await rm(pictures, { recursive: true, force: true });
    }
  });

  it('hands the page, the view and the size to the check and reports what it finds', async () => {
    const { test, bodies } = fakeTest();
    const job = { views: [{ code: 'V13', path: '/downloads' }], configs: [small], pictures: 'p' };
    const received = [];
    const checkView = async (context) => {
      received.push(context);
      return [fault('cut', 'cut text "Lưu"')];
    };
    const expect = () => 0;
    registerTests({ test, expect }, job, { checkView, axeSource: 'AXE' });
    const testInfo = { annotations: [] };
    await assert.rejects(bodies[0]({ page: 'PAGE' }, testInfo), /V13 360x740: 1 fault/);
    assert.deepEqual(received[0], { page: 'PAGE', expect, view: job.views[0], config: small, job, axeSource: 'AXE' });
    assert.deepEqual(testInfo.annotations, [{ type: 'fault', description: 'V13 360x740 dark en: cut text "Lưu"' }]);
  });
});

describe('reportFaults', () => {
  const view = { code: 'V13' };

  it('writes each fault and each note as an annotation, and fails the test for a fault', () => {
    const testInfo = { annotations: [] };
    const found = [fault('note', 'no picture V13-desktop.png, not compared'), fault('cut', 'cut text "A"'), fault('touch', 'touch area 1x1 px, 44 needed: "b"')];
    assert.throws(() => reportFaults(testInfo, view, small, found), /V13 360x740: 2 faults/);
    assert.deepEqual(testInfo.annotations, [
      { type: 'note', description: 'V13: no picture V13-desktop.png, not compared' },
      { type: 'fault', description: 'V13 360x740 dark en: cut text "A"' },
      { type: 'fault', description: 'V13 360x740 dark en: touch area 1x1 px, 44 needed: "b"' },
    ]);
  });

  it('lets the test pass when there is only a note', () => {
    const testInfo = { annotations: [] };
    reportFaults(testInfo, view, desktop, [fault('note', 'n')]);
    assert.equal(testInfo.annotations.length, 1);
  });

  it('lets the test pass when there is nothing', () => {
    const testInfo = { annotations: [] };
    reportFaults(testInfo, view, desktop, []);
    assert.deepEqual(testInfo.annotations, []);
  });

  it('writes at most eight faults of a kind and says how many more there are', () => {
    const testInfo = { annotations: [] };
    const found = Array.from({ length: 10 }, (_, index) => fault('touch', `t${index}`));
    assert.throws(() => reportFaults(testInfo, view, small, found), /10 faults/);
    assert.equal(testInfo.annotations.length, 9);
    assert.equal(testInfo.annotations.at(-1).description, 'V13 360x740 dark en: ... and 2 more');
  });
});
