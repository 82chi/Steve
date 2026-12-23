import assert from 'node:assert/strict'
import { createServer } from 'node:net'
import { chromium, expect } from '@playwright/test'

const app = await chromium.connectOverCDP('http://127.0.0.1:49243')
const page = app.contexts().flatMap(context => context.pages()).find(tab => tab.url().includes('tauri.localhost'))
assert(page, 'Expected the isolated Steve WebView2 window')
const row = page.locator('.repo-row[data-repo-id=qa-port]')
const view = row.getByTestId('status')
const launch = row.getByRole('button', { name: 'Babysit', exact: true })
let connections = 0
const external = createServer(socket => { connections += 1; socket.destroy() })
try {
  await page.getByRole('button', { name: 'Normal', exact: true }).click()
  await expect(view).toHaveText('Stopped')
  await new Promise((resolve, reject) => {
    external.once('error', reject).listen(45177, '127.0.0.1', resolve)
  })
  await expect(view).toHaveText('Port in use', { timeout: 7500 })
  await expect(launch).toBeDisabled()
  await expect(row).toHaveAttribute('data-status', 'stopped')
  await expect(row.getByRole('button', { name: 'Stop', exact: true })).toHaveCount(0)
  await expect(row.getByRole('button', { name: 'Open local URL' })).toHaveCount(0)
  await row.getByRole('button', { name: 'Actions for Port Check' }).click()
  await expect(page.getByRole('button', { name: 'Restart', exact: true })).toHaveCount(0)
  await page.keyboard.press('Escape')
  await page.screenshot({ path: '../../outputs/Steve-Port-State-Normal.png' })
  await page.getByRole('button', { name: 'Cerebro', exact: true }).click()
  await expect(view).toHaveText('Port in use')
  await expect(page.getByRole('region', { name: 'Console output' })).not.toContainText('Started root PID')
  assert.equal(connections, 0, 'Idle detection must not connect to the external socket')
  assert(external.listening, 'The external listener was stopped')
  await page.screenshot({ path: '../../outputs/Steve-Port-State-Cerebro.png' })
  await new Promise(resolve => external.close(resolve))
  await expect(view).toHaveText('Sealed', { timeout: 7500 })
  await expect(launch).toBeEnabled()
  console.log('Native UI: automatic detection in both modes, disabled controls, zero external connections, automatic release.')
} finally {
  if (external.listening) await new Promise(resolve => external.close(resolve))
  await app.close()
}
