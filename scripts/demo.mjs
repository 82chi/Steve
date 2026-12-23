import { mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { chromium } from '@playwright/test'
import { startPreview } from './serve.mjs'

const captures = resolve('captures')
await mkdir(captures, { recursive: true })
const { server, url } = await startPreview()
let browser
try {
  browser = await chromium.launch({ channel: process.env.STEVE_CHANNEL || undefined })
  const viewport = { width: 1000, height: 750 }
  const context = await browser.newContext({ viewport, recordVideo: { dir: captures, size: viewport } })
  const page = await context.newPage()
  await page.addInitScript(() => {
    let cursor
    const move = (event) => {
      if (!cursor) {
        cursor = document.createElement('span')
        cursor.setAttribute('data-demo-cursor', '')
        cursor.style.cssText = 'position:fixed;z-index:100;left:0;top:0;width:20px;height:20px;border:2px solid #b32536;border-radius:50%;box-shadow:0 0 0 2px #fff8e9;pointer-events:none'
      }
      const layer = document.querySelector('dialog[open]') ?? document.body
      if (!layer) return
      if (cursor.parentElement !== layer) layer.append(cursor)
      cursor.style.transform = 'translate(' + (event.clientX - 10) + 'px,' + (event.clientY - 10) + 'px)'
      cursor.style.background = event.buttons ? '#b3253666' : 'transparent'
    }
    for (const name of ['pointermove', 'pointerdown', 'pointerup']) document.addEventListener(name, move, true)
  })
  const capture = (name) => page.screenshot({
    path: resolve(captures, name),
    style: '[data-demo-cursor] { visibility: hidden !important; }',
  })
  const video = page.video()
  const pace = (ms = 1050) => page.waitForTimeout(ms)
  const click = async (element) => { await element.hover(); await pace(220); await element.click() }

  await page.goto(url, { waitUntil: 'domcontentloaded' })
  await page.getByTestId('splash').waitFor({ state: 'visible' })
  await capture('splash.png')
  await page.getByRole('heading', { name: 'Repositories', exact: true }).waitFor()
  await capture('main.png')
  await pace()
  await click(page.getByRole('button', { name: 'Add Repo', exact: true }))
  await pace(850)
  const dialog = page.getByRole('dialog', { name: 'Add Repo' })
  await click(dialog.getByRole('button', { name: 'Select Folder' }))
  await pace(900)
  await click(dialog.getByRole('button', { name: /Weekly Share/ }))
  await capture('add-repo.png')
  await pace(1300)
  await click(dialog.getByRole('button', { name: 'Add project' }))
  const row = page.locator('.repo-row').filter({ has: page.getByRole('button', { name: 'View console for Weekly Share', exact: true }) })
  await pace()
  await click(row.getByRole('button', { name: 'Babysit' }))
  await row.locator('.status-running').waitFor()
  await pace(1500)
  await click(page.getByRole('button', { name: 'Cerebro', exact: true }))
  await pace(950)
  await click(page.getByRole('button', { name: 'Expand Console' }))
  await pace(1200)
  await page.locator('.toast').waitFor({ state: 'hidden' })
  await capture('console-focus.png')
  await click(row.getByRole('button', { name: 'Stop', exact: true }))
  await row.locator('.status-stopped').waitFor()
  await pace(1050)
  await click(page.getByRole('button', { name: 'Restore layout' }))
  await pace(850)
  await click(page.getByRole('button', { name: 'Normal', exact: true }))
  await pace(1100)
  await context.close()
  await video.saveAs(resolve(captures, 'steve-demo.webm'))
  await video.delete()

  const errors = await browser.newContext({ viewport })
  const errorPage = await errors.newPage()
  await errorPage.goto(url + '/?scenario=conflict')
  const kintai = errorPage.locator('.repo-row').filter({ has: errorPage.getByRole('button', { name: 'View console for 勤怠 AutoFill', exact: true }) })
  await kintai.getByRole('button', { name: 'Babysit' }).click()
  await kintai.locator('.status-conflict').waitFor()
  await errorPage.screenshot({ path: resolve(captures, 'port-conflict.png') })
  await errors.close()
  console.log('Screenshots and steve-demo.webm are in ' + captures)
} finally {
  await browser?.close()
  server.close()
}
