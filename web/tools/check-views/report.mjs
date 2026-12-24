import { stripVTControlCharacters } from 'node:util';

const LAST_LINES = 20;

function clean(text) {
  return stripVTControlCharacters(text).trim();
}

function testsOf(suite) {
  const own = (suite.specs ?? []).flatMap((spec) => spec.tests);
  return [...own, ...(suite.suites ?? []).flatMap(testsOf)];
}

function annotated(test, type) {
  return test.annotations.filter((note) => note.type === type).map((note) => note.description);
}

/** The errors of a test that failed for another reason than the faults it named. */
function unfinished(test) {
  if (test.status !== 'unexpected' || annotated(test, 'fault').length > 0) {
    return [];
  }
  const messages = test.results.at(-1).errors.map((error) => clean(error.message));
  return messages.length > 0 ? messages : ['a check did not finish'];
}

function lost(run) {
  const tail = clean(run.output).split('\n').slice(-LAST_LINES);
  return [`no report was written; the runner ended with ${run.signal ?? run.code}`, ...tail];
}

function plural(count, word) {
  return `${count} ${word}${count === 1 ? '' : 's'}`;
}

function summaryOf(faults, problems, job) {
  if (problems.length > 0) {
    return 'check-views: the checks could not be finished';
  }
  if (faults.length > 0) {
    const views = new Set(faults.map((line) => line.split(' ')[0]));
    return `check-views: ${plural(faults.length, 'fault')} in ${plural(views.size, 'view')}`;
  }
  return `check-views: ok, ${plural(job.views, 'view')} in ${plural(job.sizes, 'size')}`;
}

/**
 * Reads the report that Playwright wrote (null when it wrote none) into what is printed:
 * notes, faults, problems of the run itself, and one closing line.
 */
export function summarize(report, run, job) {
  const tests = report === null ? [] : report.suites.flatMap(testsOf);
  const notes = tests.flatMap((test) => annotated(test, 'note'));
  const faults = tests.flatMap((test) => annotated(test, 'fault'));
  const problems = report === null ? lost(run) : [...report.errors.map((error) => clean(error.message)), ...tests.flatMap(unfinished)];
  if (report !== null && tests.length === 0 && problems.length === 0) {
    problems.push('no check ran');
  }
  return {
    notes,
    faults,
    problems,
    summary: summaryOf(faults, problems, job),
    ok: faults.length === 0 && problems.length === 0,
  };
}
