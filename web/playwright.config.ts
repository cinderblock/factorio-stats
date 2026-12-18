import { defineConfig } from '@playwright/test';

// Browser tests of the dashboard against a real headless Factorio server and the real daemon. They are run by
// daemon/tests/factorio.rs (`web_dashboard_in_a_browser`), which starts both and passes the address and tokens in
// through FACTORIO_E2E_* variables.
export default defineConfig({
  testDir: 'e2e',
  testMatch: '*.e2e.ts',
  outputDir: 'test-results',
  workers: 1,
  retries: 0,
  forbidOnly: true,
  reporter: 'list',
  timeout: 60_000,
  expect: { timeout: 15_000 },
  use: { headless: true, actionTimeout: 15_000 },
});
