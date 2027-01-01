import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { appCommand, extensionCommand, contextOptions, JOB_ENV, pictureHeight, pictureName, pictureScale, readJob, sizeLabel, toPosix } from './job.mjs';

/** The first bytes of a PNG file: the signature, the length and name of the header chunk, and the width. */
function pngHeader(width, height = 0) {
  const bytes = Buffer.alloc(24);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(bytes);
  bytes.write('IHDR', 12, 'latin1');
  bytes.writeUInt32BE(width, 16);
  bytes.writeUInt32BE(height, 20);
  return bytes;
}

describe('job', () => {
  it('writes a size as width x height', () => {
    assert.equal(sizeLabel([360, 740, 'dark', 'en']), '360x740');
  });

  it('names the pictures of a view: desktop and phone, light and dark', () => {
    assert.equal(pictureName('V13', [1440, 900, 'light', 'vi']), 'V13-desktop.png');
    assert.equal(pictureName('V13', [1440, 900, 'dark', 'en']), 'V13-desktop-dark.png');
    assert.equal(pictureName('V13', [390, 844, 'light', 'vi']), 'V13-phone.png');
    assert.equal(pictureName('V13', [390, 844, 'dark', 'en']), 'V13-phone-dark.png');
  });

  it('has no picture for the other sizes', () => {
    assert.equal(pictureName('V13', [360, 740, 'dark', 'en']), null);
    assert.equal(pictureName('V13', [820, 1000, 'light', 'vi']), null);
  });

  it('opens the browser at the size, theme and language, without motion', () => {
    assert.deepEqual(contextOptions([390, 844, 'dark', 'en']), {
      viewport: { width: 390, height: 844 },
      colorScheme: 'dark',
      locale: 'en',
      reducedMotion: 'reduce',
      bypassCSP: true,
      deviceScaleFactor: 1,
    });
  });

  it('opens the browser at the scale the picture was drawn at', () => {
    assert.equal(contextOptions([1440, 900, 'light', 'vi'], 2).deviceScaleFactor, 2);
  });

  describe('pictureScale', () => {
    let dir;

    before(async () => {
      dir = await mkdtemp(path.join(os.tmpdir(), 'xdl-job-test-'));
      await writeFile(path.join(dir, 'V13-desktop.png'), pngHeader(2880, 3466));
      await writeFile(path.join(dir, 'V13-desktop-dark.png'), pngHeader(1440, 1005));
      await writeFile(path.join(dir, 'V13-phone.png'), pngHeader(780, 2648));
      await writeFile(path.join(dir, 'V30-desktop.png'), pngHeader(1000));
    });

    after(async () => {
      await rm(dir, { recursive: true, force: true });
    });

    it('is the width of the picture divided by the width of the viewport', () => {
      assert.equal(pictureScale(dir, 'V13', [1440, 900, 'light', 'vi']), 2);
      assert.equal(pictureScale(dir, 'V13', [390, 844, 'light', 'vi']), 2);
      assert.equal(pictureScale(dir, 'V13', [1440, 900, 'dark', 'en']), 1);
    });

    it('is 1 where the size has no picture or the file is missing', () => {
      assert.equal(pictureScale(dir, 'V13', [360, 740, 'dark', 'en']), 1);
      assert.equal(pictureScale(dir, 'V13', [390, 844, 'dark', 'en']), 1);
    });

    it('is 1 for a width that is no scale, so that the comparison reports the size', () => {
      assert.equal(pictureScale(dir, 'V30', [1440, 900, 'light', 'vi']), 1);
    });

    it('has the height of the picture in css pixels', () => {
      assert.equal(pictureHeight(dir, 'V13', [1440, 900, 'light', 'vi']), 1733);
      assert.equal(pictureHeight(dir, 'V13', [1440, 900, 'dark', 'en']), 1005);
      assert.equal(pictureHeight(dir, 'V13', [390, 844, 'light', 'vi']), 1324);
    });

    it('has the height of the size where there is no picture', () => {
      assert.equal(pictureHeight(dir, 'V13', [360, 740, 'dark', 'en']), 740);
      assert.equal(pictureHeight(dir, 'V13', [390, 844, 'dark', 'en']), 844);
    });
  });

  it('prints paths with /', () => {
    assert.equal(toPosix('a\\b\\c', '\\'), 'a/b/c');
    assert.equal(toPosix('a/b/c'), 'a/b/c');
  });

  it('starts the app with the sample data on the given port', () => {
    assert.equal(
      appCommand(4321),
      'npm run dev -w @xdownloader/app-web -- --mode sample --host 127.0.0.1 --port 4321 --strictPort',
    );
  });

  it('starts the preview of the extension on the given port', () => {
    assert.equal(extensionCommand(4322), 'npm run preview -w @xdownloader/extension -- --port 4322 --strictPort');
  });

  it('reads the job from the environment', () => {
    assert.deepEqual(readJob({ [JOB_ENV]: '{"views":[]}' }), { views: [] });
  });

  it('says how to start the checks when the job is missing', () => {
    assert.throws(() => readJob({}), /XDL_CHECK_VIEWS is not set: start the checks with node web\/tools\/check-views\.mjs/);
  });
});
