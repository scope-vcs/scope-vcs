import assert from 'node:assert/strict'
import { test } from 'node:test'
import { baseUrl, loadPagesInBrowser, requestRepoPath, withPage } from './browser-smoke.mjs'

async function assertAligned(page, selector) {
  const row = page.locator(selector).first()
  await row.waitFor()
  const bounds = await row.evaluate(element => {
    const bar = document.querySelector('.repository-bar')
    const left = bar.firstElementChild.getBoundingClientRect().left
    const right = bar.lastElementChild.getBoundingClientRect().right
    const rect = element.getBoundingClientRect()
    return { left: rect.left - left, right: rect.right - right }
  })
  assert.deepEqual(bounds, { left: 0, right: 0 }, selector)
}

test('repository content keeps the navbar edges while data loads and after it arrives', async () => {
  await withPage(requestRepoPath, async page => {
    for (const [path, pending, ready] of [
      ['', '[aria-busy] > div:first-child', 'main div:has(> h1.page-title)'],
      ['/requests', '[aria-busy] > div:first-child', 'main section > div:has(> h1.page-title)'],
      ['/requests/req_demo_ready', '[aria-busy] .request-detail-header > div:first-child', '.presentation-navigation'],
    ]) {
      const gate = Promise.withResolvers()
      await page.route('**/_serverFn/**', async route => {
        await gate.promise
        await route.continue()
      })
      try {
        await page.goto(baseUrl + requestRepoPath + path, { waitUntil: 'domcontentloaded' })
        await assertAligned(page, 'main ' + pending)
      } finally {
        gate.resolve()
        await page.unrouteAll({ behavior: 'wait' })
      }
      await page.locator('main [data-slot="pending-surface"]').first().waitFor({ state: 'hidden' })
      await assertAligned(page, ready)
    }
  }, { prepare: loadPagesInBrowser, viewport: { width: 1440, height: 900 } })
})
