import assert from 'node:assert/strict'
import { test } from 'node:test'
import { assertMobileFilesCollapsed, baseUrl, repoPath, requestRepoPath, waitForClientHydration, withPage } from './browser-smoke.mjs'

const viewport = { width: 1280, height: 900 }

test('Home opens the visible README before the file tree and keeps updates accessible', async () => {
  await withPage(requestRepoPath, async (page) => {
    const readme = page.getByRole('region', { name: 'Repository README' })
    await readme.locator('article h1').waitFor()
    assert.equal(await page.getByLabel('Repository file navigator').count(), 0)
    const updates = page.getByRole('button', { name: 'Updates', exact: true })
    await waitForClientHydration(updates)
    await updates.click()
    await page.getByRole('option', { name: /Document release flow/ }).waitFor()
    await page.keyboard.press('Escape')
    assert.equal(await page.getByRole('link', { name: 'Manage access' }).count(), 0)
    assert.equal(await page.getByRole('alert').count(), 0)
    assert.equal(await page.getByRole('button', { name: 'Request public feedback' }).count(), 0)
    const browse = page.getByRole('navigation', { name: 'Primary' }).getByRole('link', { name: 'Code', exact: true })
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

test('the repository HTML leads Home and its clone popover stays on a narrow screen', async () => {
  await withPage(repoPath, async (page) => {
    const preview = page.locator('iframe[title="README.html preview"]')
    await preview.waitFor()
    const clone = page.getByRole('button', { name: 'Clone', exact: true })
    const desktopWidth = (await preview.boundingBox()).width
    for (const width of [2000, 320]) {
      await page.setViewportSize({ width, height: 740 })
      const bounds = await preview.boundingBox()
      const toolbarEnd = await clone.boundingBox()
      assert.ok(bounds.y < 220)
      assert.ok(bounds.x > 0)
      assert.equal(bounds.x + bounds.width, toolbarEnd.x + toolbarEnd.width)
      const center = await page.getByRole('main').evaluate(element => element.clientWidth / 2)
      assert.equal(bounds.x + bounds.width / 2, center)
      if (width === 2000) assert.equal(bounds.width, desktopWidth)
    }
    await waitForClientHydration(clone)
    await clone.click()
    const panel = page.getByRole('dialog', { name: 'Clone the Public view' })
    await panel.waitFor()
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
