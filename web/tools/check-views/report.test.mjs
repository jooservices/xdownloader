import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { summarize } from './report.mjs';

const job = { views: 2, sizes: 6 };
const done = { code: 1, signal: null, output: '' };

function test(status, annotations = [], errors = []) {
  return { status, annotations, results: [{ errors }] };
}

function fault(description) {
  return { type: 'fault', description };
}

function report(tests, errors = []) {
  return {
    errors,
    suites: [{ title: 'views.spec.mjs', suites: [{ title: 'V13', suites: [{ title: '1440x900 light vi', specs: [{ tests }] }] }] }],
  };
}

describe('summarize', () => {
  it('says ok when every check passed', () => {
    const found = summarize(report([test('expected'), test('expected')]), done, job);
    assert.deepEqual(found, { notes: [], faults: [], problems: [], summary: 'check-views: ok, 2 views in 6 sizes', ok: true });
  });

  it('lists the notes, then the faults, and counts the faults and their views', () => {
    const tests = [
      test('unexpected', [{ type: 'note', description: 'V13: no picture V13-phone.png, not compared' }, fault('V13 360x740 dark en: cut text "A"')]),
      test('unexpected', [fault('V15 390x844 light vi: focus not visible on "B"'), fault('V15 390x844 light vi: cut text "C"')]),
      test('expected'),
    ];
    const found = summarize(report(tests), done, job);
    assert.deepEqual(found.notes, ['V13: no picture V13-phone.png, not compared']);
    assert.deepEqual(found.faults, [
      'V13 360x740 dark en: cut text "A"',
      'V15 390x844 light vi: focus not visible on "B"',
      'V15 390x844 light vi: cut text "C"',
    ]);
    assert.equal(found.summary, 'check-views: 3 faults in 2 views');
    assert.equal(found.ok, false);
  });

  it('says one fault in one view in the singular', () => {
    const found = summarize(report([test('unexpected', [fault('V13 x: y')])]), done, job);
    assert.equal(found.summary, 'check-views: 1 fault in 1 view');
  });

  it('does not fail on a note alone', () => {
    const found = summarize(report([test('expected', [{ type: 'note', description: 'V13: n' }])]), done, job);
    assert.equal(found.ok, true);
    assert.deepEqual(found.notes, ['V13: n']);
  });

  it('shows the error of a check that failed in another way, without colours', () => {
    const errors = [{ message: '\u001b[31mError: page.goto: net::ERR_CONNECTION_REFUSED\u001b[39m\n  at x' }];
    const found = summarize(report([test('unexpected', [], errors)]), done, job);
    assert.deepEqual(found.problems, ['Error: page.goto: net::ERR_CONNECTION_REFUSED\n  at x']);
    assert.equal(found.summary, 'check-views: the checks could not be finished');
    assert.equal(found.ok, false);
  });

  it('says so when a check failed without a message', () => {
    const found = summarize(report([test('unexpected')]), done, job);
    assert.deepEqual(found.problems, ['a check did not finish']);
  });

  it('does not count a failed check twice when it already named its faults', () => {
    const found = summarize(report([test('unexpected', [fault('V13 a: b')], [{ message: 'V13 360x740: 1 fault' }])]), done, job);
    assert.deepEqual(found.problems, []);
  });

  it('shows the errors of the runner itself', () => {
    const found = summarize(report([], [{ message: 'Error: Process from config.webServer was not able to start.' }]), done, job);
    assert.deepEqual(found.problems, ['Error: Process from config.webServer was not able to start.']);
  });

  it('says so when no check ran', () => {
    assert.deepEqual(summarize(report([]), done, job).problems, ['no check ran']);
  });

  it('reads suites without specs and specs without suites', () => {
    const bare = { errors: [], suites: [{ title: 'file' }, { title: 'file', specs: [{ tests: [test('expected')] }] }] };
    assert.equal(summarize(bare, done, job).ok, true);
  });

  it('shows the end of the output of the runner when it wrote no report', () => {
    const output = Array.from({ length: 30 }, (_, index) => `line ${index}`).join('\n');
    const found = summarize(null, { code: 1, signal: null, output }, job);
    assert.equal(found.problems[0], 'no report was written; the runner ended with 1');
    assert.equal(found.problems.length, 21);
    assert.equal(found.problems.at(-1), 'line 29');
    assert.equal(found.ok, false);
  });

  it('names the signal when the runner was stopped', () => {
    const found = summarize(null, { code: null, signal: 'SIGTERM', output: '' }, job);
    assert.equal(found.problems[0], 'no report was written; the runner ended with SIGTERM');
  });
});
