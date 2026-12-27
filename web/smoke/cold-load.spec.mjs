import assert from 'node:assert/strict'
import { setTimeout as delay } from 'node:timers/promises'
import { test } from 'node:test'
import { repoPath, withPage } from './browser-smoke.mjs'
import { serverFunctionName } from './server-functions-smoke.mjs'

const viewport = { width: 1280, height: 900 }
const LATE_ARRIVAL_WINDOW_MS = 750

function recordFirstPaint() {
  const record = { paintedAt: null, settledAt: null, framesSincePaint: 0, skeletons: [], requests: [], shifts: [] }
  globalThis.__coldLoad = record
  const paint = () => performance.getEntriesByName('scope:route-paint')
    .findLast((mark) => mark.detail?.routeId !== '/$owner/$repo')
  const fetch = globalThis.fetch
  globalThis.fetch = function (input, init) {
    const url = new URL(typeof input === 'string' || input instanceof URL ? input : input.url, location.href)
    if (url.pathname.startsWith('/_serverFn/')) record.requests.push({ at: performance.now(), url: url.href })
    return fetch.call(this, input, init)
  }
  new PerformanceObserver((list) => {
    for (const entry of list.getEntries()) record.shifts.push({ at: entry.startTime, value: entry.value })
  }).observe({ type: 'layout-shift', buffered: true })
  const check = () => {
    const mark = paint()
    if (!mark) return
    record.paintedAt = mark.startTime
    for (const skeleton of document.querySelectorAll('[data-slot="skeleton"], [data-slot="pending-surface"]')) {
      if (skeleton.getClientRects().length > 0) record.skeletons.push(skeleton.outerHTML.slice(0, 120))
    }
  }
  new MutationObserver(check).observe(document, { childList: true, subtree: true })
  const frame = () => {
    check()
    if (record.paintedAt !== null && record.settledAt === null && ++record.framesSincePaint === 2) record.settledAt = performance.now()
    requestAnimationFrame(frame)
  }
  requestAnimationFrame(frame)
}

const loadedAheadOfCode = 'loadRepoFileList_createServerFn_handler'

for (const [page, path, ahead] of [['Home', repoPath, loadedAheadOfCode], ['Code', `${repoPath}/code`], ['Requests', `${repoPath}/requests`]]) {
  test(`a cold load of ${page} paints once with all of its data`, async () => {
    await withPage(path, async () => {}, { viewport })
    await withPage(path, async (tab) => {
      await delay(LATE_ARRIVAL_WINDOW_MS)
      const record = await tab.evaluate(() => globalThis.__coldLoad)
      assert.notEqual(record.settledAt, null, `${page} never painted with its loader's data`)
      assert.deepEqual({
        loaded: record.requests.filter(({ at }) => at >= record.paintedAt).map(({ url }) => serverFunctionName({ url: () => url })).filter((name) => name !== ahead),
        placeholders: [...new Set(record.skeletons)],
        layoutShift: record.shifts.filter(({ at }) => at >= record.settledAt).reduce((sum, { value }) => sum + value, 0),
      }, { loaded: [], placeholders: [], layoutShift: 0 }, `${page} changed after it appeared`)
    }, { prepare: (tab) => tab.addInitScript(recordFirstPaint), viewport })
  })
}

test('a page the server filled in is readable before its scripts run', async () => {
  await withPage(repoPath, async () => {}, { viewport })
  await withPage(repoPath, async (tab) => {
    const heading = tab.getByRole('heading', { level: 1 })
    for (let attempt = 0; attempt < 5 && await heading.count() === 0; attempt++) await tab.reload()
    assert.equal(await heading.evaluate((element) => element.checkVisibility({ opacityProperty: true })), true)
  }, {
    javaScriptEnabled: false,
    prepare: async (tab) => {
      const animations = await tab.context().newCDPSession(tab)
      await animations.send('Animation.enable')
      await animations.send('Animation.setPlaybackRate', { playbackRate: 0 })
    },
    viewport,
  })
})
