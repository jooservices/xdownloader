// The configuration that Playwright loads for check-views.mjs. The work is in config.mjs.
import { defineConfig } from '@playwright/test';
import { configFromEnv } from './config.mjs';

export default defineConfig(configFromEnv(process.env));
