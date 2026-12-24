import { spawn } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import net from 'node:net';

const LIMIT_MS = 20 * 60 * 1000;
const KEEP_CHARS = 200_000;

/** The program of Playwright, to be started with node (never through a shell). */
export function playwrightCli() {
  return createRequire(import.meta.url).resolve('@playwright/test/cli');
}

/** A port on this computer that nothing uses now. */
export function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

/**
 * Starts a program without a shell and waits for it. It is stopped after `limit` ms.
 * The answer is its code, the signal that ended it and the end of what it printed.
 */
export function spawnRunner({ file, args, env, cwd, limit = LIMIT_MS }) {
  return new Promise((resolve) => {
    const child = spawn(file, args, {
      env,
      cwd,
      stdio: ['ignore', 'pipe', 'pipe'],
      timeout: limit,
      killSignal: 'SIGTERM',
    });
    let output = '';
    const keep = (chunk) => {
      output = (output + chunk).slice(-KEEP_CHARS);
    };
    child.stdout.setEncoding('utf8').on('data', keep);
    child.stderr.setEncoding('utf8').on('data', keep);
    child.on('error', (error) => resolve({ code: null, signal: null, output: error.message }));
    child.on('close', (code, signal) => resolve({ code, signal, output }));
  });
}

/** The JSON report that Playwright wrote; null when there is none or it is not JSON. */
export async function readReport(file) {
  try {
    return JSON.parse(await readFile(file, 'utf8'));
  } catch {
    return null;
  }
}
