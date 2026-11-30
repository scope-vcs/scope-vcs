import assert from 'node:assert/strict'
import { test } from 'node:test'
import { repo, repoPath, withPage } from './browser-smoke.mjs'
import { serverFunctionName } from './server-functions-smoke.mjs'

test('an interrupted stream recovers through failed reloads without replacing repository data', async () => {
  let interrupted = false
  let failedReloads = 0
  let streamRequests = 0
  const prepare = async (page) => {
    page.on('request', (request) => {
      if (new URL(request.url()).pathname.endsWith(`/v1/repos/${repo}/events`)) streamRequests += 1
    })
    await page.addInitScript(() => {
      const originalFetch = window.fetch.bind(window)
      window.fetch = (input, init) => {
        const url = typeof input === 'string' ? input : input.url ?? String(input)
        if (!new URL(url, location.href).pathname.endsWith('/events')) return originalFetch(input, init)
        const controller = new AbortController()
        init?.signal?.addEventListener('abort', () => controller.abort(), { once: true })
        window.__interruptRepoStream = () => controller.abort()
        return originalFetch(input, { ...init, signal: controller.signal })
      }
    })
    await page.route((url) => url.pathname.endsWith(`/v1/repos/${repo}/events`), (route) => {
      if (!interrupted) return route.continue()
      const stale = new URL(route.request().url())
      stale.searchParams.set('since', '1')
      return route.continue({ url: stale.toString() })
    })
    await page.route('**/_serverFn/**', async (route) => {
      if (interrupted && failedReloads < 2 && serverFunctionName(route.request()) === 'loadRepoLiveState_createServerFn_handler') {
        failedReloads += 1
        return route.fulfill({ status: 503, contentType: 'text/plain', body: 'Injected temporary outage' })
      }
      return route.continue()
    })
  }
  await withPage(`${repoPath}/code`, async (page) => {
    const activity = page.getByLabel('Latest repository change', { exact: true })
    const navigator = page.getByLabel('Repository file navigator', { exact: true })
    await activity.waitFor()
    await navigator.waitFor()
    const preview = page.locator('iframe[title="README.html preview"]')
    await preview.waitFor()
    await page.waitForFunction(() => globalThis.__TSR_ROUTER__?.state.status === 'idle' && window.__interruptRepoStream)
    const initialActivity = await activity.innerText()
    const initialContent = await page.getByRole('tabpanel').innerText()
    const originalNavigator = await navigator.elementHandle()
    const originalPreview = await preview.elementHandle()
    await page.evaluate(() => {
      window.__repoRecoveryBlanked = false
      window.__repoRecoveryObserver = new MutationObserver(() => {
        if (!document.querySelector('[aria-label="Repository file navigator"]') ||
            !document.querySelector('[aria-label="Latest repository change"]')?.textContent?.trim()) {
          window.__repoRecoveryBlanked = true
        }
      })
      window.__repoRecoveryObserver.observe(document.body, { childList: true, subtree: true })
    })
    interrupted = true
    await page.evaluate(() => window.__interruptRepoStream())
    await page.waitForResponse((response) =>
      serverFunctionName(response.request()) === 'loadRepoLiveState_createServerFn_handler' && response.status() === 200,
    { timeout: 15_000 })
    await page.waitForFunction(() => globalThis.__TSR_ROUTER__?.state.status === 'idle')
    assert.equal(failedReloads, 2)
    assert.ok(streamRequests >= 2, 'the event stream must reconnect')
    assert.equal(await originalNavigator.evaluate((node) => node.isConnected), true)
    assert.equal(await originalPreview.evaluate((node) => node.isConnected), true)
    assert.equal(await activity.innerText(), initialActivity)
    assert.equal(await page.getByRole('tabpanel').innerText(), initialContent)
    assert.equal(await page.evaluate(() => {
      window.__repoRecoveryObserver.disconnect()
      return window.__repoRecoveryBlanked
    }), false)
  }, { prepare })
})
