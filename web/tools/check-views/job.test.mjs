import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { appCommand, contextOptions, JOB_ENV, pictureName, readJob, sizeLabel, toPosix } from './job.mjs';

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

  it('reads the job from the environment', () => {
    assert.deepEqual(readJob({ [JOB_ENV]: '{"views":[]}' }), { views: [] });
  });

  it('says how to start the checks when the job is missing', () => {
    assert.throws(() => readJob({}), /XDL_CHECK_VIEWS is not set: start the checks with node web\/tools\/check-views\.mjs/);
  });
});
