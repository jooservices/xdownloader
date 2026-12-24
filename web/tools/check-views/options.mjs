export class UsageError extends Error {
  constructor(message) {
    super(message);
    this.name = 'UsageError';
  }
}

export const USAGE = [
  'Usage: node web/tools/check-views.mjs [V13 V15 ...] [--url <address>] [--pictures <folder>] [--views <file>]',
  '  V13 V15 ...  the views to check; none means every view of the table',
  '  --url        an app that already runs (an address on this computer); without it the app is started with the sample data',
  '  --pictures   the folder of the pictures, default docs/design',
  '  --views      the table of views, default web/tools/check-views/views.json',
  'Exit: 0 all checks passed, 1 a fault was found, 2 the call is wrong.',
].join('\n');

const VALUES = new Map([
  ['--url', 'url'],
  ['--pictures', 'pictures'],
  ['--views', 'views'],
]);

const HOSTS = new Set(['127.0.0.1', 'localhost', '[::1]']);

function localAddress(text) {
  try {
    const address = new URL(text);
    return address.protocol === 'http:' && HOSTS.has(address.hostname);
  } catch {
    return false;
  }
}

function viewCode(word) {
  if (!/^v\d+$/i.test(word)) {
    throw new UsageError(`${word} is not a view code (for example V13)`);
  }
  return word.toUpperCase();
}

/** Reads the words after `node check-views.mjs`; a wrong word is a UsageError. */
export function parseArgs(argv) {
  const args = { codes: [], url: null, pictures: null, views: null, help: false };
  for (let at = 0; at < argv.length; at += 1) {
    const word = argv[at];
    if (word === '--help') {
      args.help = true;
    } else if (VALUES.has(word)) {
      at += 1;
      if (at >= argv.length) {
        throw new UsageError(`${word} needs a value`);
      }
      args[VALUES.get(word)] = argv[at];
    } else if (word.startsWith('--')) {
      throw new UsageError(`unknown option ${word}`);
    } else {
      args.codes.push(viewCode(word));
    }
  }
  if (args.url !== null && !localAddress(args.url)) {
    throw new UsageError('--url takes only an address on this computer, for example http://127.0.0.1:5173');
  }
  return args;
}
