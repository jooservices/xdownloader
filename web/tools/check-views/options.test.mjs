import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { parseArgs, UsageError, USAGE } from './options.mjs';

describe('options', () => {
  it('has no view, no address and no help by default', () => {
    assert.deepEqual(parseArgs([]), { codes: [], url: null, pictures: null, views: null, help: false });
  });

  it('reads view codes in any case and writes them in capitals', () => {
    assert.deepEqual(parseArgs(['V13', 'v15']).codes, ['V13', 'V15']);
  });

  it('reads the values of --url, --pictures and --views', () => {
    const args = parseArgs(['--url', 'http://127.0.0.1:4000', '--pictures', 'p', '--views', 'v.json', 'V13']);
    assert.deepEqual(args, { codes: ['V13'], url: 'http://127.0.0.1:4000', pictures: 'p', views: 'v.json', help: false });
  });

  it('accepts the addresses of this computer only', () => {
    for (const url of ['http://127.0.0.1:1', 'http://localhost:5173/', 'http://[::1]:80']) {
      assert.equal(parseArgs(['--url', url]).url, url);
    }
  });

  it('refuses another address', () => {
    assert.throws(() => parseArgs(['--url', 'https://example.com']), /only an address on this computer/);
  });

  it('refuses a text that is not an address', () => {
    assert.throws(() => parseArgs(['--url', 'not a url']), /only an address on this computer/);
  });

  it('refuses an address that is not http', () => {
    assert.throws(() => parseArgs(['--url', 'ftp://127.0.0.1']), /only an address on this computer/);
  });

  it('asks for the value of an option', () => {
    assert.throws(() => parseArgs(['--views']), /--views needs a value/);
  });

  it('refuses an option it does not know', () => {
    assert.throws(() => parseArgs(['--bogus']), /unknown option --bogus/);
  });

  it('refuses a word that is not a view code', () => {
    assert.throws(() => parseArgs(['13']), /13 is not a view code/);
  });

  it('knows --help', () => {
    assert.equal(parseArgs(['--help']).help, true);
  });

  it('gives usage errors a name of their own', () => {
    assert.ok(new UsageError('x') instanceof Error);
    assert.equal(new UsageError('x').name, 'UsageError');
  });

  it('prints the call of the ticket in the usage', () => {
    assert.match(USAGE, /node web\/tools\/check-views\.mjs \[V13 V15 \.\.\.\]/);
  });
});
