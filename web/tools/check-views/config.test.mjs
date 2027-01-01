import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { buildConfig, configFromEnv, JOB_ENV } from './config.mjs';

const job = {
  baseUrl: 'http://127.0.0.1:4321',
  pictures: 'C:/repo/docs/design',
  runDir: 'C:/tmp/run',
  report: 'C:/tmp/run/report.json',
  app: null,
};

describe('buildConfig', () => {
  it('compares pictures by name with 1 % of the pixels allowed to differ, and never writes a picture', () => {
    const config = buildConfig(job);
    assert.equal(config.snapshotPathTemplate, 'C:/repo/docs/design/{arg}{ext}');
    assert.deepEqual(config.expect, { toHaveScreenshot: { maxDiffPixelRatio: 0.01 } });
    assert.equal(config.updateSnapshots, 'none');
  });

  it('runs only the spec of the script, once, and writes a JSON report', () => {
    const config = buildConfig(job);
    assert.equal(config.testMatch, 'views.spec.mjs');
    assert.equal(config.retries, 0);
    assert.deepEqual(config.reporter, [['json', { outputFile: 'C:/tmp/run/report.json' }]]);
    assert.equal(config.outputDir, 'C:/tmp/run/results');
    assert.equal(config.use.baseURL, 'http://127.0.0.1:4321');
  });

  it('loads the helpers as they are, and only the spec and the config through the transform of Playwright', () => {
    assert.deepEqual(buildConfig(job).build, { external: ['**/check-views/!(*.spec|*.config).mjs'] });
  });

  it('starts no app when one already runs', () => {
    assert.equal('webServer' in buildConfig(job), false);
  });

  it('starts the app and waits for its address when none runs', () => {
    const app = { command: 'npm run dev', cwd: 'C:/repo' };
    const { webServer } = buildConfig({ ...job, app });
    assert.deepEqual(webServer, [{
      command: 'npm run dev',
      cwd: 'C:/repo',
      url: 'http://127.0.0.1:4321',
      reuseExistingServer: false,
      timeout: 120_000,
      stdout: 'ignore',
      stderr: 'pipe',
    }]);
  });

  it('starts the preview of the extension, and both servers when the app is needed too', () => {
    const extension = { baseUrl: 'http://127.0.0.1:4322', command: 'npm run preview', cwd: 'C:/repo' };
    const { webServer } = buildConfig({ ...job, extension });
    assert.deepEqual(webServer, [{
      command: 'npm run preview',
      cwd: 'C:/repo',
      url: 'http://127.0.0.1:4322',
      reuseExistingServer: false,
      timeout: 120_000,
      stdout: 'ignore',
      stderr: 'pipe',
    }]);
    const both = buildConfig({ ...job, app: { command: 'npm run dev', cwd: 'C:/repo' }, extension }).webServer;
    assert.deepEqual(both.map((server) => server.command), ['npm run dev', 'npm run preview']);
  });

  it('builds the configuration of the job in the environment', () => {
    assert.equal(configFromEnv({ [JOB_ENV]: JSON.stringify(job) }).use.baseURL, job.baseUrl);
  });
});
