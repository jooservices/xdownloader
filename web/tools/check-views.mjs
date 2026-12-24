// Opens every view of the app at four sizes in both languages and finds what a person would overlook:
// pictures that differ, axe faults (WCAG 2.2 AA), sideways scroll, cut text, small touch areas, a hidden focus.
// node web/tools/check-views.mjs [V13 V15 ...] ; exit 1 with view, size and fault
import path from 'node:path';
import { run } from './check-views/cli.mjs';

const configs = [[1440,900,'light','vi'],[1440,900,'dark','en'],[390,844,'light','vi'],[390,844,'dark','en'],[360,740,'dark','en'],[820,1000,'light','vi']]

process.exitCode = await run({
  argv: process.argv.slice(2),
  configs,
  root: path.resolve(import.meta.dirname, '..', '..'),
});
