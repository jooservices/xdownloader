import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { UsageError } from './options.mjs';
import { DEFAULT_VIEWS, loadViews, selectViews } from './views.mjs';

describe('views', () => {
  let dir;

  before(async () => {
    dir = await mkdtemp(path.join(os.tmpdir(), 'xdl-views-test-'));
  });

  after(async () => {
    await rm(dir, { recursive: true, force: true });
  });

  async function table(name, content) {
    const file = path.join(dir, name);
    await writeFile(file, typeof content === 'string' ? content : JSON.stringify(content));
    return file;
  }

  async function refused(name, content, message) {
    const file = await table(name, content);
    await assert.rejects(loadViews(file), (error) => error instanceof UsageError && message.test(error.message));
  }

  it('loads a table of views', async () => {
    const entries = { V13: { path: '/downloads' }, V15: { path: '/downloads/dl_0/overview', ready: 'main' } };
    assert.deepEqual(await loadViews(await table('ok.json', entries)), entries);
  });

  it('loads the table that comes with the script', async () => {
    const entries = await loadViews(DEFAULT_VIEWS);
    assert.equal(entries.V13.path, '/downloads');
  });

  it('refuses a file that is missing', async () => {
    await assert.rejects(
      loadViews(path.join(dir, 'nothing.json')),
      (error) => error instanceof UsageError && /cannot read the table of views .*nothing\.json/.test(error.message),
    );
  });

  it('refuses a file that is not JSON', async () => {
    await refused('bad.json', '{', /cannot read the table of views/);
  });

  it('refuses a table that is not an object', async () => {
    await refused('array.json', [], /must be an object/);
    await refused('null.json', 'null', /must be an object/);
    await refused('text.json', '"x"', /must be an object/);
  });

  it('refuses a key that is not a view code', async () => {
    await refused('key.json', { page: { path: '/x' } }, /page is not a view code/);
  });

  it('refuses an entry that is not an object', async () => {
    await refused('entry.json', { V13: '/downloads' }, /V13 needs an object/);
    await refused('entry-null.json', { V13: null }, /V13 needs an object/);
  });

  it('refuses an address that does not start with /', async () => {
    await refused('path-text.json', { V13: { path: 'downloads' } }, /V13 needs a "path" that starts with \//);
    await refused('path-none.json', { V13: {} }, /V13 needs a "path" that starts with \//);
  });

  it('refuses a ready selector that is not text', async () => {
    await refused('ready.json', { V13: { path: '/x', ready: 4 } }, /V13: "ready" must be a selector/);
  });

  it('accepts a view of the extension and refuses another host', async () => {
    const ok = { V69: { path: '/popup.html', host: 'extension', ready: '.missed-row' } };
    assert.deepEqual(await loadViews(await table('host.json', ok)), ok);
    await refused('host-bad.json', { V69: { path: '/x', host: 'desktop' } }, /V69: "host" must be "app" or "extension"/);
  });

  it('registers V65, V66, V67 and V69, the extension views, with the sample data of their previews', async () => {
    const entries = await loadViews(DEFAULT_VIEWS);
    assert.deepEqual(entries.V65, { path: '/popup-downloads.html', host: 'extension', ready: '.down-row' });
    assert.deepEqual(entries.V66, { path: '/popup-media.html', host: 'extension', ready: '.media-row' });
    assert.deepEqual(entries.V67, { path: '/player-button.html', host: 'extension', ready: '.on-player' });
    assert.deepEqual(entries.V69, { path: '/popup.html', host: 'extension', ready: '.missed-row' });
  });

  const entries = {
    V15: { path: '/b' },
    V08: { path: '/a' },
    V13: { path: '/c', ready: 'main' },
  };

  it('selects every view when no code is given, in the order of their numbers', () => {
    assert.deepEqual(
      selectViews(entries, []),
      [
        { code: 'V08', path: '/a' },
        { code: 'V13', path: '/c', ready: 'main' },
        { code: 'V15', path: '/b' },
      ],
    );
  });

  it('selects the given views once each', () => {
    assert.deepEqual(
      selectViews(entries, ['V15', 'V13', 'V15']).map((view) => view.code),
      ['V13', 'V15'],
    );
  });

  it('names the views it knows when a code is unknown', () => {
    assert.throws(() => selectViews(entries, ['V99']), (error) => error instanceof UsageError && /unknown view V99 \(known: V08 V13 V15\)/.test(error.message));
  });

  it('refuses a table without views', () => {
    assert.throws(() => selectViews({}, []), /there is no view to check/);
  });
});
