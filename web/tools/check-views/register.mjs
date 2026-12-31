import { capped, formatFault, formatNote } from './faults.mjs';
import { contextOptions, pictureScale, sizeLabel } from './job.mjs';

/**
 * Writes what a check found into the report of Playwright: a fault or a note per line. A fault also
 * fails the test, so that Playwright itself does not call the run green.
 */
export function reportFaults(testInfo, view, config, faults) {
  for (const item of capped(faults)) {
    const note = item.kind === 'note';
    testInfo.annotations.push({
      type: note ? 'note' : 'fault',
      description: note ? formatNote(view, item) : formatFault(view, config, item),
    });
  }
  const failed = faults.filter((item) => item.kind !== 'note').length;
  if (failed > 0) {
    throw new Error(`${view.code} ${sizeLabel(config)}: ${failed} fault${failed === 1 ? '' : 's'}`);
  }
}

/** One test for every view at every size, in the browser that the size describes. */
export function registerTests({ test, expect }, job, { checkView, axeSource }) {
  for (const view of job.views) {
    test.describe(view.code, () => {
      for (const config of job.configs) {
        test.describe(`${sizeLabel(config)} ${config[2]} ${config[3]}`, () => {
          test.use(contextOptions(config, pictureScale(job.pictures, view.code, config)));
          test('check', async ({ page }, testInfo) => {
            const faults = await checkView({ page, expect, view, config, job, axeSource });
            reportFaults(testInfo, view, config, faults);
          });
        });
      }
    });
  }
}
