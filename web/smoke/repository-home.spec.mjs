import assert from 'node:assert/strict'
import { test } from 'node:test'
import { serverFunctionName } from './server-functions-smoke.mjs'
import { controlRepositoryEvents } from './repo-refresh-smoke.mjs'
import { assertMobileFilesCollapsed, baseUrl, loadPagesInBrowser, repoPath, requestRepoPath, waitForClientHydration, withPage } from './browser-smoke.mjs'

const viewport = { width: 1280, height: 900 }

test('returning to Home reuses the layout, theme and visible content', async () => {
  let listed
  await withPage(requestRepoPath, async page => {
    await listed
    const reads = []
    page.on('request', request => {
      const name = serverFunctionName(request)
      if (/^load(RepoHome|Theme|RepoFileList|RequestQueueBootstrap)_/.test(name)) reads.push(name)
    })
    const primary = page.getByRole('navigation', { name: 'Primary' })
    const updates = page.getByRole('button', { name: 'Updates', exact: true })
    await primary.getByRole('link', { name: 'Requests' }).click()
    await page.locator('main a[href*="/requests/req_"]').first().waitFor()
    await primary.getByRole('link', { name: 'Home' }).click()
    await updates.waitFor()
    await page.getByRole('link', { name: 'Terms', exact: true }).click()
    await updates.waitFor({ state: 'detached' })
    await page.goBack()
    await page.getByRole('link', { name: /Add bounded retry timing/ }).waitFor()
    assert.deepEqual(reads, [])
    await updates.focus()
    await page.keyboard.press('Enter')
    await page.getByRole('option', { name: /Document release flow/ }).waitFor()
  }, { viewport, prepare: page => { listed = page.waitForEvent('requestfinished', isFileList) } })
})

async function previewReadme(page) {
  const chooser = page.getByLabel('Preview a home on this device')
  await waitForClientHydration(chooser)
  await chooser.setInputFiles({ name: 'index.html', mimeType: 'text/html', buffer: Buffer.from('<scope-readme/>') })
  return page.locator('summary').filter({ hasText: 'README' })
}

test('existing README links still open their document on the standard home', async () => {
  await withPage(`${requestRepoPath}#readme`, async page => {
    await page.getByRole('region', { name: 'Repository README' }).locator('article h1').waitFor()
  })
})

test('Standard home opens review, updates and source without exposing runs publicly', async () => {
  await withPage(requestRepoPath, async (page) => {
    const nav = page.locator('.standard-home nav')
    assert.equal(await nav.getByRole('link', { name: 'Runs' }).count(), 0)
    assert.equal(await nav.getByRole('link', { name: 'Review' }).getAttribute('href'), `${requestRepoPath}/requests`)
    assert.equal(await nav.getByRole('link', { name: 'Files' }).getAttribute('href'), `${requestRepoPath}/code`)
    await page.getByRole('link', { name: /Add bounded retry timing/ }).waitFor()
    assert.equal(await page.getByLabel('Repository file navigator').count(), 0)
    const updates = page.getByRole('button', { name: 'Updates', exact: true })
    await waitForClientHydration(updates)
    await updates.click()
    await page.getByRole('option', { name: /Document release flow/ }).waitFor()
    await page.keyboard.press('Escape')
    assert.equal(await page.getByRole('link', { name: 'Manage access' }).count(), 0)
    assert.equal(await page.getByRole('alert').count(), 0)
    assert.equal(await page.getByRole('button', { name: 'Request public feedback' }).count(), 0)
    await page.getByRole('button', { name: 'Repository tools' }).click()
    const browse = page.getByRole('dialog', { name: 'Repository tools' }).getByRole('link', { name: 'Code', exact: true })
    await waitForClientHydration(browse)
    await browse.click()
    await page.waitForURL((url) => url.pathname === `${requestRepoPath}/code`)
    await page.getByRole('tab', { name: 'README.md', exact: true }).waitFor()
    await page.getByLabel('Repository file navigator').waitFor()
    await page.getByRole('button', { name: 'Languages: Markdown 100.0%', exact: true }).waitFor()
    await page.goto(`${baseUrl}${repoPath}/code?file=src%2Fapp.ts`)
    await page.getByRole('tab', { name: 'src/app.ts', exact: true }).waitFor()
    await page.locator('pre code').filter({ hasText: 'export function greet' }).waitFor()
  }, { viewport })
})

test('Home loads the file list once, after its own data, and not again for a push', async () => {
  const log = []
  let emit
  let listed
  await withPage(requestRepoPath, async page => {
    await listed
    const list = log.indexOf('start loadRepoFileList')
    for (const name of ['loadRepoHome', 'loadRequestQueueBootstrap']) {
      const finished = log.indexOf(`finish ${name}`)
      assert.ok(finished !== -1 && finished < list, `${name} finishes before the file list starts`)
    }
    await Promise.all([
      page.waitForResponse(response => serverFunctionName(response.request()).startsWith('loadRequestQueueBootstrap_')),
      emit({ RepositoryChanged: { reason: 'push-received' } }),
    ])
    await page.waitForLoadState('networkidle')
    assert.equal(log.filter(entry => entry === 'start loadRepoFileList').length, 1)
  }, { viewport, prepare: async page => {
    await loadPagesInBrowser(page)
    emit = await recordReads(page, log)
    listed = page.waitForRequest(isFileList)
  } })
})

test('Home leaves the file list alone when the visitor saves data', async () => {
  const log = []
  await withPage(requestRepoPath, async page => {
    await page.waitForLoadState('networkidle')
    assert.ok(log.includes('finish loadRequestQueueBootstrap'))
    assert.equal(log.includes('start loadRepoFileList'), false)
  }, { viewport, prepare: async page => {
    await loadPagesInBrowser(page)
    await recordReads(page, log)
    await page.addInitScript(() => Object.defineProperty(navigator, 'connection', { value: { saveData: true } }))
  } })
})

test('a served standard home carries requests without the file list or file count', async () => {
  const page = await (await fetch(`${baseUrl}${requestRepoPath}`)).text()
  assert.match(page, /requestQueue/)
  assert.doesNotMatch(page, /repoContent|repoFileSummary/)
})

test('leaving Home for Requests stops the early file list', async () => {
  let held
  await withPage(requestRepoPath, async page => {
    const list = await held
    await Promise.all([
      page.waitForEvent('requestfailed', request => request === list),
      page.getByRole('navigation', { name: 'Primary' }).getByRole('link', { name: 'Requests' }).click(),
    ])
    await page.locator('main a[href*="/requests/req_"]').first().waitFor()
  }, { viewport, settle: false, prepare: page => {
    held = page.waitForRequest(isFileList)
    return page.route('**/_serverFn/**', route => isFileList(route.request()) ? undefined : route.continue())
  } })
})

test('Code opens after the early file list failed on Home', async () => {
  let dropped = 0
  await withPage(requestRepoPath, async page => {
    await page.waitForLoadState('networkidle')
    assert.equal(dropped, 1)
    await page.locator('main a[href$="/code"]').first().evaluate(link => link.click())
    await page.getByRole('tab', { name: 'README.md', exact: true }).waitFor()
    assert.equal(await page.getByRole('button', { name: 'Retry', exact: true }).count(), 0)
  }, { viewport, prepare: async page => {
    await controlRepositoryEvents(page)
    await page.route('**/_serverFn/**', route => {
      if (dropped || !isFileList(route.request())) return route.continue()
      dropped += 1
      return route.abort()
    })
  } })
})

function isFileList(request) {
  return serverFunctionName(request).startsWith('loadRepoFileList_')
}

function recordReads(page, log) {
  const record = event => request => log.push(`${event} ${serverFunctionName(request).split('_')[0]}`)
  page.on('request', record('start'))
  page.on('requestfinished', record('finish'))
  return controlRepositoryEvents(page)
}

test('Home loads the HTML preview on demand and keeps Clone on a narrow screen', async () => {
  await withPage(`${repoPath}?preview=home`, async (page) => {
    const readme = await previewReadme(page)
    await waitForClientHydration(readme)
    const preview = page.locator('iframe[title="README.html preview"]')
    assert.equal(await preview.count(), 0)
    await readme.click()
    await preview.waitFor()
    for (const width of [2000, 320]) {
      await page.setViewportSize({ width, height: 740 })
      const bounds = await preview.boundingBox()
      assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= width)
    }
    await page.getByRole('button', { name: 'Repository tools' }).click()
    const panel = page.getByRole('dialog', { name: 'Repository tools' })
    await panel.getByRole('button', { name: 'Clone', exact: true }).click()
    await panel.getByText('Clone Public view', { exact: true }).hover({ trial: true })
    const box = await panel.boundingBox()
    assert.ok(box.x >= 0 && box.x + box.width <= 320)
  }, { viewport })
})

test('central search opens files, keeps the open file, and honors keyboard rules', async () => {
  await withPage(`${repoPath}/code`, async (page) => {
    await page.getByRole('tab', { name: 'README.html', exact: true }).waitFor()
    await page.getByRole('tab', { name: 'README.html', exact: true }).dblclick()
    const search = page.getByRole('combobox', { name: 'Search requests, history and files' })
    const trigger = page.getByRole('button', { name: 'Search repository' })
    await waitForClientHydration(trigger)
    await page.getByRole('tab', { name: 'README.html', exact: true }).focus()
    await page.keyboard.press('/')
    await page.waitForFunction(() => document.activeElement?.getAttribute('role') === 'combobox')
    await search.fill('src/')
    await page.getByRole('option', { name: 'src/app.ts' }).waitFor()
    await page.keyboard.press('Meta+k')
    await page.keyboard.type('app.ts')
    assert.equal(await search.inputValue(), 'app.ts')
    await page.getByRole('option', { name: 'src/app.ts' }).waitFor()
    await page.keyboard.press('Enter')
    await page.locator('pre code').filter({ hasText: 'export function greet' }).waitFor()
    assert.equal(new URL(page.url()).searchParams.get('file'), 'src/app.ts')
    assert.equal(await page.getByRole('tab', { name: 'README.html', exact: true }).count(), 1)
    await trigger.click()
    await search.fill('does-not-exist')
    await page.getByText('No matches.', { exact: true }).waitFor()
    await page.keyboard.press('Escape')
    assert.equal(await page.getByRole('listbox', { name: 'Search results' }).count(), 0)
    await page.evaluate(() => {
      const textarea = document.createElement('textarea')
      textarea.dataset.finderTest = 'true'
      document.body.append(textarea)
      textarea.focus()
    })
    await page.keyboard.press('/')
    assert.equal(await page.locator('textarea[data-finder-test]').inputValue(), '/')
    await page.locator('textarea[data-finder-test]').evaluate((element) => element.remove())
    await page.setViewportSize({ width: 390, height: 844 })
    await page.getByRole('tab', { name: 'src/app.ts', exact: true }).focus()
    await page.keyboard.press('Control+k')
    await page.waitForFunction(() => document.activeElement?.getAttribute('role') === 'combobox')
    assert.equal(await search.inputValue(), '')
    await search.fill('README.html')
    await page.getByRole('option', { name: 'README.html' }).waitFor()
    await search.focus()
    await page.keyboard.press('Enter')
    await page.getByRole('tab', { name: 'README.html', exact: true }).waitFor()
    await search.waitFor({ state: 'hidden' })
    await page.waitForURL((url) => url.searchParams.get('file') === 'README.html')
    await assertMobileFilesCollapsed(page, 2)
  }, { viewport })
})

test('a signed-out invitation link preserves the requested settings section through sign-in', async () => {
  const destination = `${requestRepoPath}/settings?section=invite`
  await withPage(destination, async (page) => {
    const link = page.getByRole('link', { name: 'Sign in and return' })
    await waitForClientHydration(link)
    const target = new URL(await link.getAttribute('href'), baseUrl)
    assert.equal(target.searchParams.get('redirect_url'), destination)
    assert.equal(await page.getByRole('alert').count(), 0)
  }, { viewport: { width: 390, height: 844 } })
})

test('local home preview replaces the overview and preserves repository navigation', async () => {
  await withPage(`${requestRepoPath}?preview=home`, async page => {
    const chooser = page.getByLabel('Preview a home on this device')
    await waitForClientHydration(chooser)
    const review = page.getByRole('link', { name: 'Review', exact: true })
    await review.waitFor()
    const open = html => chooser.setInputFiles({ name: 'index.html', mimeType: 'text/html', buffer: Buffer.from(html) })
    await open('<a href="https://outside.example">Unsafe</a>')
    await page.getByRole('alert').waitFor()
    await open('<h2>Review desk</h2><nav><a href="scope:code">Browse source</a><a href="scope:updates">Latest changes</a></nav><scope-files/><scope-requests/>')
    const title = page.getByRole('heading', { name: 'Review desk' })
    await title.waitFor()
    const files = page.getByRole('link', { name: /^\d+ files?$/ })
    await files.waitFor()
    assert.equal(await review.count(), 0)
    await page.getByRole('button', { name: 'Latest changes' }).click()
    await page.getByRole('option', { name: /Document release flow/ }).waitFor()
    await page.keyboard.press('Escape')
    await page.getByRole('button', { name: 'Standard home' }).click()
    await review.waitFor()
    assert.equal(await files.count(), 0)
    await page.getByRole('button', { name: 'Custom home' }).click()
    await files.waitFor()
    await page.getByRole('link', { name: 'Browse source' }).click()
    await page.waitForURL(url => url.pathname === `${requestRepoPath}/code`)
  }, { viewport: { width: 375, height: 760 } })
})

test('a failed custom home keeps the standard home usable and offers a retry', async () => {
  const isHome = request => serverFunctionName(request) === 'loadRepoHome_createServerFn_handler'
  await withPage(requestRepoPath, async page => {
    const alert = page.getByRole('alert').filter({ hasText: 'Couldn’t load the custom home' })
    await alert.waitFor()
    await page.getByRole('link', { name: 'Review', exact: true }).waitFor()
    await page.unroute('**/_serverFn/**')
    const retried = page.waitForResponse(response => isHome(response.request()) && response.ok())
    await alert.getByRole('button', { name: 'Retry' }).click()
    await retried
    await alert.waitFor({ state: 'hidden' })
  }, {
    viewport: { width: 375, height: 812 },
    prepare: async page => {
      await loadPagesInBrowser(page)
      await controlRepositoryEvents(page)
      await page.route('**/_serverFn/**', route => isHome(route.request()) ? route.abort() : route.continue())
    },
  })
})
