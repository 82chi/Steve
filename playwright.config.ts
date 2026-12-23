import { defineConfig } from '@playwright/test'

export default defineConfig({
  testDir: './tests',
  timeout: 25_000,
  fullyParallel: true,
  workers: 2,
  reporter: [['list'], ['json', { outputFile: 'test-results/results.json' }]],
  use: {
    baseURL: 'http://127.0.0.1:4317',
    viewport: { width: 1000, height: 750 },
    channel: process.env.STEVE_CHANNEL || undefined,
    permissions: ['clipboard-read', 'clipboard-write'],
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
  webServer: {
    command: 'node scripts/serve.mjs 4317',
    url: 'http://127.0.0.1:4317',
    timeout: 15_000,
    reuseExistingServer: false,
  },
})
