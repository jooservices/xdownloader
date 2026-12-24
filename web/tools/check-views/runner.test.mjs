import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { freePort, playwrightCli, readReport, spawnRunner } from './runner.mjs';

describe('runner', () => {
  let dir;

  before(async () => {
    dir = await mkdtemp(path.join(os.tmpdir(), 'xdl-runner-test-'));
  });

  after(async () => {
    await rm(dir, { recursive: true, force: true });
  });

  function node(script, extra = {}) {
    return { file: process.execPath, args: ['-e', script], env: process.env, cwd: dir, ...extra };
  }

  it('finds the program of Playwright', () => {
    assert.match(playwrightCli().replaceAll('\\', '/'), /node_modules\/@playwright\/test\/cli\.js$/);
  });

  it('gives a port that is free', async () => {
    const port = await freePort();
    assert.ok(Number.isInteger(port) && port > 0);
    await new Promise((done, fail) => {
      const server = net.createServer().once('error', fail);
      server.listen(port, '127.0.0.1', () => server.close(done));
    });
  });

  it('runs a program and returns its code and what it printed on both streams', async () => {
    const run = await spawnRunner(node('console.log("out"); console.error("err"); process.exit(3)'));
    assert.equal(run.code, 3);
    assert.equal(run.signal, null);
    assert.match(run.output, /out/);
    assert.match(run.output, /err/);
  });

  it('returns code 0 for a program that succeeds', async () => {
    assert.equal((await spawnRunner(node('0'))).code, 0);
  });

  it('keeps only the end of a very long output', async () => {
    const run = await spawnRunner(node('process.stdout.write("a".repeat(500000) + "END")'));
    assert.ok(run.output.length <= 200_000);
    assert.ok(run.output.endsWith('END'));
  });

  it('stops a program that runs longer than the limit', async () => {
    const run = await spawnRunner(node('setTimeout(() => {}, 20000)', { limit: 300 }));
    assert.ok(run.signal !== null || run.code !== 0);
  });

  it('says so when the program cannot be started', async () => {
    const run = await spawnRunner({ file: path.join(dir, 'no-such-program'), args: [], env: process.env, cwd: dir });
    assert.equal(run.code, null);
    assert.match(run.output, /ENOENT/);
  });

  it('reads the report', async () => {
    const file = path.join(dir, 'report.json');
    await writeFile(file, '{"suites":[]}');
    assert.deepEqual(await readReport(file), { suites: [] });
  });

  it('has no report when the file is missing or is not JSON', async () => {
    assert.equal(await readReport(path.join(dir, 'missing.json')), null);
    const file = path.join(dir, 'broken.json');
    await writeFile(file, '{');
    assert.equal(await readReport(file), null);
  });
});
