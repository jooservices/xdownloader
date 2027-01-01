/** The environment variable that carries the job from check-views.mjs to the Playwright runner. */
export const JOB_ENV = 'XDL_CHECK_VIEWS';

function server({ command, cwd }, url) {
  return { command, cwd, url, reuseExistingServer: false, timeout: 120_000, stdout: 'ignore', stderr: 'pipe' };
}

/** The configuration of the Playwright run of one job. */
export function buildConfig(job) {
  const config = {
    testMatch: 'views.spec.mjs',
    outputDir: `${job.runDir}/results`,
    snapshotPathTemplate: `${job.pictures}/{arg}{ext}`,
    updateSnapshots: 'none',
    fullyParallel: true,
    retries: 0,
    timeout: 60_000,
    reporter: [['json', { outputFile: job.report }]],
    expect: { toHaveScreenshot: { maxDiffPixelRatio: 0.01 } },
    use: { baseURL: job.baseUrl },
    // The helpers are plain JavaScript: Playwright loads them as they are, so the lines of an error
    // and of the coverage stay the lines of the file. Only the spec and the config are transformed.
    build: { external: ['**/check-views/!(*.spec|*.config).mjs'] },
  };
  const servers = [];
  if (job.app !== null) {
    servers.push(server(job.app, job.baseUrl));
  }
  if (job.extension) {
    servers.push(server(job.extension, job.extension.baseUrl));
  }
  if (servers.length > 0) {
    config.webServer = servers.length === 1 ? servers[0] : servers;
  }
  return config;
}

/** The configuration for the job in the environment. This file must not import job.mjs: the config loads before the transform is set. */
export function configFromEnv(env) {
  return buildConfig(JSON.parse(env[JOB_ENV]));
}
