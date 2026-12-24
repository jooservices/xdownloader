// The test that Playwright loads for check-views.mjs. The work is in register.mjs and page-check.mjs.
import { expect, test } from '@playwright/test';
import { readJob } from './job.mjs';
import { checkView, loadAxe } from './page-check.mjs';
import { registerTests } from './register.mjs';

registerTests({ test, expect }, readJob(process.env), { checkView, axeSource: loadAxe() });
