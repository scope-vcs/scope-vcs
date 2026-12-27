import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  assertCurrentRepoSection,
  assertNoHorizontalOverflow,
  repoPath,
  requestRepoPath,
  waitForClientHydration,
  withPage,
} from './browser-smoke.mjs'
import { controlRepositoryEvents } from './repo-refresh-smoke.mjs'
import { serverFunctionName } from './server-functions-smoke.mjs'

test('public repository requests route is anonymously readable', async () => {
  await withPage(`${repoPath}/requests`, async (page) => {
    await assertCurrentRepoSection(page, 'Requests')
    assert.equal(await page.getByRole('button', { name: 'Request public feedback' }).count(), 0)
    await page.getByRole('heading', { name: 'No open public requests' }).waitFor()
    await page.getByRole('button', { name: 'Copy Git clone command' }).waitFor()
    assert.equal(await page.getByRole('link', { name: 'Browse code' }).getAttribute('href'), `${repoPath}/code`)
    assert.equal(await page.getByRole('heading', { level: 2, name: /^your work$/i }).count(), 0)
    assert.equal(await page.getByRole('button', { name: /Set aside/ }).count(), 0)
    assert.equal(await page.getByRole('button', { name: /Unclaimed/ }).count(), 0)
    assert.equal(await page.getByRole('button', { name: /Done/ }).count(), 0)
  })
})

test('a failed visual leaves the native request status and standard view available', async () => {
  await withPage(`${requestRepoPath}/requests/req_demo_ready?preview=presentation`, async page => {
    const chooser = page.getByLabel('Local preview')
    await waitForClientHydration(chooser)
    const file = (name, html) => ({ name, mimeType: 'text/html', buffer: Buffer.from(html) })
    await chooser.setInputFiles([
      file('index.html', '<h1>Retry timing</h1><scope-visual name="wide"/>'),
      file('wide.html', '<div style="width:5000px">Too wide</div>'),
    ])
    await page.getByRole('alert').filter({ hasText: /wider than the page/ }).waitFor()
    await page.getByText('Awaiting maintainer', { exact: true }).waitFor()
    await assertNoHorizontalOverflow(page)
    await page.getByRole('button', { name: 'More options' }).press('Enter')
    await page.getByRole('button', { name: 'Standard view' }).press('Enter')
    await page.getByRole('heading', { name: 'Add bounded retry timing' }).waitFor()
  }, { viewport: { width: 375, height: 760 } })
})

test('enlarging a visual keeps what the reviewer did in it, and Escape from inside puts it back', async () => {
  await withPage(`${requestRepoPath}/requests/req_demo_ready?preview=presentation`, async page => {
    const chooser = page.getByLabel('Local preview')
    await waitForClientHydration(chooser)
    const file = (name, html) => ({ name, mimeType: 'text/html', buffer: Buffer.from(html) })
    await chooser.setInputFiles([
      file('index.html', '<h1>Count</h1><scope-visual name="count"/>'),
      file('count.html', '<button>0</button><script>document.querySelector("button").onclick = e => e.target.textContent++</script>'),
    ])
    const count = page.frameLocator('iframe[title="count"]').getByRole('button')
    await count.click()
    await page.getByRole('button', { name: 'Enlarge count' }).click()
    const enlarged = page.getByRole('dialog', { name: 'count' })
    await enlarged.waitFor()
    await count.click()
    assert.equal(await count.textContent(), '2')
    await count.press('Escape')
    await enlarged.waitFor({ state: 'detached' })
    assert.equal(await count.textContent(), '2')
  })
})

test('a presentation adds no space above its first line, whatever element wraps it', async () => {
  await withPage(`${requestRepoPath}/requests/req_demo_ready?preview=presentation`, async page => {
    const chooser = page.getByLabel('Local preview')
    await waitForClientHydration(chooser)
    for (const root of ['section', 'article', 'main']) {
      const html = `<${root}><h2>Starts with ${root}</h2></${root}>`
      await chooser.setInputFiles({ name: 'index.html', mimeType: 'text/html', buffer: Buffer.from(html) })
      const heading = page.getByRole('heading', { name: `Starts with ${root}` })
      await heading.waitFor()
      const offset = await heading.evaluate(element =>
        element.getBoundingClientRect().top - element.closest('.presentation').getBoundingClientRect().top)
      assert.equal(offset, 0, `<${root}> adds space above the presentation`)
    }
  })
})

test('one retry from the collapsed Requests sidebar recovers the queue and its filter', async () => {
  const query = 'no-such-title'
  const isQueue = (request) => serverFunctionName(request).startsWith('loadRequestQueueBootstrap')
  let queueRequested = false
  const interrupt = (route) => {
    if (!isQueue(route.request())) return route.continue()
    queueRequested = true
    return route.abort()
  }
  await withPage(`${requestRepoPath}/requests/req_demo_ready`, async (page) => {
    await waitForClientHydration(page.getByRole('heading', { name: 'Add bounded retry timing' }))
    assert.equal(queueRequested, false, 'opening a request with its sidebar hidden should leave the queue unloaded')
    await page.keyboard.press('[')
    const sidebar = page.getByRole('complementary', { name: 'Requests workspace' })
    const filter = sidebar.getByRole('searchbox', { name: 'Search requests' })
    const retry = sidebar.getByRole('button', { name: 'Try again' })
    await retry.waitFor()
    await Promise.all([
      page.waitForEvent('requestfailed', (request) => isQueue(request) && request.url().includes(query)),
      filter.fill(query),
    ])
    await page.unroute('**/_serverFn/**', interrupt)
    await sidebar.getByRole('button', { name: 'Collapse requests sidebar' }).click()
    const alert = sidebar.getByRole('button', { name: 'Show request error' })
    await alert.waitFor()
    assert.equal(await retry.isVisible(), false)
    await alert.press('Enter')
    await retry.click()
    await sidebar.getByText('No matching requests.').waitFor()
    assert.equal(await filter.inputValue(), query)
    await filter.clear()
    await sidebar.getByRole('link', { name: /Add bounded retry timing/ }).waitFor()
  }, { prepare: (page) => page.route('**/_serverFn/**', interrupt) })
})

test('global search finds open asks by handle and by text', async () => {
  await withPage(`${requestRepoPath}/requests`, async (page) => {
    const firstRequest = page.locator('main a[href*="/requests/req_"]').first()
    const originalHref = await firstRequest.getAttribute('href')
    const search = page.getByRole('combobox', { name: 'Search requests, history and files' })
    const trigger = page.getByRole('button', { name: 'Search repository' })
    await trigger.click()
    await search.fill('r-1')
    await page.getByRole('option', { name: /Login times out after 30 seconds on slow connections/ }).waitFor()
    await search.fill('slow connections')
    await page.getByRole('option', { name: /Login times out after 30 seconds on slow connections/ }).click()
    await page.waitForURL(/\/requests\/req_demo_asked$/)
    const task = page.getByRole('region', { name: 'Help with this request' })
    await task.getByText('Preview the agent task').click()
    assert.equal(await page.getByText('Feedback wanted').count(), 0)
    assert.match(await task.innerText(), /Session check failed/)
    await trigger.click()
    await search.fill('r-61')
    await page.getByRole('option', { name: /Billing settings stay light in dark mode/ }).click()
    await page.waitForURL(/\/requests\/req_demo_asked_duplicate$/)
    await page.keyboard.press('[')
    const filter = page.getByRole('searchbox', { name: 'Search requests', exact: true })
    await filter.fill('no-such-title')
    await page.getByText('No matching requests.').waitFor()
    await page.keyboard.press('Meta+k')
    await page.waitForFunction(() => document.activeElement?.getAttribute('role') === 'combobox')
    await page.keyboard.type('r-61')
    await page.getByRole('option', { name: /Billing settings stay light in dark mode/ }).waitFor()
    await page.keyboard.press('Escape')
    await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Search requests')
    await page.getByRole('button', { name: 'Collapse requests sidebar' }).click()
    await page.getByRole('button', { name: 'Show request filter' }).click()
    await filter.waitFor()
    assert.equal(await filter.inputValue(), 'no-such-title')
    await page.keyboard.press('Escape')
    await page.getByRole('button', { name: 'Expand requests sidebar' }).click()
    await page.setViewportSize({ width: 390, height: 844 })
    const back = page.getByRole('navigation', { name: 'Request navigation' }).getByRole('link', { name: 'Requests' })
    await back.press('/')
    const requestSearch = page.getByRole('combobox', { name: 'Search requests', exact: true })
    assert.equal(await requestSearch.evaluate((element) => element === document.activeElement), true)
    await page.keyboard.press('Escape')
    await back.click()
    await page.getByRole('button', { name: 'Hide sidebar' }).click()
    await page.waitForURL((url) => url.pathname === `${requestRepoPath}/requests`)
    await firstRequest.waitFor()
    assert.equal(await firstRequest.getAttribute('href'), originalHref)
  })
})

test('an update to the open request leaves its comments undrawn', async () => {
  let emit
  let updated = false
  await withPage(`${requestRepoPath}/requests/req_demo_ready`, async (page) => {
    await page.waitForFunction(() => globalThis.__scopeDraws.RequestDiscussionThread > 0)
    await page.evaluate(() => { globalThis.__scopeDraws = {} })
    updated = true
    await emit({ RepositoryChanged: { reason: 'push-received' } })
    await page.getByRole('heading', { level: 1, name: 'A newer title' }).waitFor()
    assert.equal(await page.evaluate(() => globalThis.__scopeDraws.RequestDiscussionThread), undefined)
  }, { prepare: async (page) => {
    await page.addInitScript(countDraws)
    emit = await controlRepositoryEvents(page)
    await page.route('**/_serverFn/**', async (route) => {
      if (!updated || !serverFunctionName(route.request()).startsWith('loadRequestState_')) return route.continue()
      updated = false
      const response = await route.fetch()
      return route.fulfill({ response, body: retitled(await response.text()) })
    })
  } })
})

function retitled(body) {
  return JSON.stringify(JSON.parse(body, (_key, value) => {
    const at = value?.k?.indexOf?.('title') ?? -1
    if (at >= 0) value.v[at] = { t: 1, s: 'A newer title' }
    return value
  }))
}

for (const [page, path, component] of [
  ['comments', `${requestRepoPath}/requests/req_demo_ready`, 'RequestDiscussionThread'],
  ['changed files', `${requestRepoPath}/requests/req_demo_ready/changes`, 'FileSystemTreeNodeRow'],
]) {
  test(`activity elsewhere in the repository leaves a request's ${page} undrawn`, async () => {
    let emit
    await withPage(path, async (tab) => {
      await tab.waitForFunction((name) => globalThis.__scopeDraws[name] > 0, component)
      await tab.evaluate(() => { globalThis.__scopeDraws = {} })
      await Promise.all([
        tab.waitForResponse((response) => serverFunctionName(response.request()).startsWith('loadRequestState_')),
        emit({ RepositoryChanged: { reason: 'request-identity-edited' } }),
      ])
      await tab.waitForLoadState('networkidle')
      const draws = await tab.evaluate(() => globalThis.__scopeDraws)
      assert.ok(draws.RepoLayoutProvider > 0, 'the event refreshed the page')
      assert.equal(draws[component], undefined)
    }, { prepare: async (tab) => {
      await tab.addInitScript(countDraws)
      emit = await controlRepositoryEvents(tab)
    } })
  })
}

function countDraws() {
  const performedWork = 1
  globalThis.__scopeDraws = {}
  const count = (fiber) => {
    for (let node = fiber; node; node = node.sibling) {
      const name = node.type?.name ?? node.type?.type?.name
      if (name && node !== node.alternate && node.flags & performedWork) globalThis.__scopeDraws[name] = (globalThis.__scopeDraws[name] ?? 0) + 1
      if (node.child !== node.alternate?.child) count(node.child)
    }
  }
  globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    renderers: new Map(),
    inject: () => 1,
    onCommitFiberUnmount() {},
    onPostCommitFiberRoot() {},
    onCommitFiberRoot: (_renderer, root) => count(root.current),
  }
}
