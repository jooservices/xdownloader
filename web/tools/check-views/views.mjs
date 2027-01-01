import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { toPosix } from './job.mjs';
import { UsageError } from './options.mjs';

/** The views of the real app that can be opened by an address. */
export const DEFAULT_VIEWS = path.join(import.meta.dirname, 'views.json');

function problem(code, entry) {
  if (!/^V\d+$/.test(code)) {
    return `${code} is not a view code`;
  }
  if (typeof entry !== 'object' || entry === null) {
    return `${code} needs an object`;
  }
  if (typeof entry.path !== 'string' || !entry.path.startsWith('/')) {
    return `${code} needs a "path" that starts with /`;
  }
  if (entry.ready !== undefined && typeof entry.ready !== 'string') {
    return `${code}: "ready" must be a selector`;
  }
  if (entry.host !== undefined && entry.host !== 'app' && entry.host !== 'extension') {
    return `${code}: "host" must be "app" or "extension"`;
  }
  return null;
}

/** Reads a table: view code to { path, host?, ready? }; host is "app" (the default) or "extension" (its preview). A wrong table is a UsageError that says what is wrong. */
export async function loadViews(file) {
  const name = toPosix(file);
  let table;
  try {
    table = JSON.parse(await readFile(file, 'utf8'));
  } catch (error) {
    throw new UsageError(`cannot read the table of views ${name}: ${error.message}`);
  }
  if (typeof table !== 'object' || table === null || Array.isArray(table)) {
    throw new UsageError(`the table of views ${name} must be an object`);
  }
  for (const [code, entry] of Object.entries(table)) {
    const wrong = problem(code, entry);
    if (wrong !== null) {
      throw new UsageError(`the table of views ${name}: ${wrong}`);
    }
  }
  return table;
}

function byNumber(a, b) {
  return Number(a.code.slice(1)) - Number(b.code.slice(1));
}

/** The views to check: the given codes, or all of the table. */
export function selectViews(table, codes) {
  const known = Object.keys(table);
  const wanted = codes.length === 0 ? known : [...new Set(codes)];
  const views = wanted.map((code) => {
    if (table[code] === undefined) {
      throw new UsageError(`unknown view ${code} (known: ${[...known].sort().join(' ')})`);
    }
    return { code, ...table[code] };
  });
  if (views.length === 0) {
    throw new UsageError('there is no view to check');
  }
  return views.sort(byNumber);
}
