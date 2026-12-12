import assert from 'node:assert/strict'
import { test } from 'node:test'
import { assertMobileFilesCollapsed, baseUrl, repoPath, requestRepoPath, waitForClientHydration, withPage } from './browser-smoke.mjs'

const viewport = { width: 1280, height: 900 }

test('Home shows visible updates and the README before opening the file tree', async () => {
  await withPage(requestRepoPath, async (page) => {
    const readme = page.getByRole('region', { name: 'Repository README' })
    await readme.locator('article h1').waitFor()
    await page.getByRole('button', { name: 'Languages: Markdown 100.0%', exact: true }).waitFor()
    assert.equal(await page.getByLabel('Repository file navigator').count(), 0)
    const updates = page.getByRole('region', { name: 'Latest updates' })
    await updates.getByRole('link').first().waitFor()
    assert.match(await updates.getByRole('link').first().getAttribute('href'), /\/updates\//)
    assert.equal(await page.getByRole('link', { name: 'Manage access' }).count(), 0)
    assert.equal(await page.getByRole('alert').count(), 0)
    assert.equal(await page.getByRole('button', { name: 'Request public feedback' }).count(), 0)
    const browse = page.getByRole('link', { name: 'Browse code', exact: true })
    await waitForClientHydration(browse)
    await browse.click()
    await page.waitForURL((url) => url.pathname === `${requestRepoPath}/code`)
    await page.getByRole('tab', { name: 'README.md', exact: true }).waitFor()
    await page.getByLabel('Repository file navigator').waitFor()
    await page.goto(`${baseUrl}${repoPath}/code?file=src%2Fapp.ts`)
    await page.getByRole('tab', { name: 'src/app.ts', exact: true }).waitFor()
    await page.locator('pre code').filter({ hasText: 'export function greet' }).waitFor()
  }, { viewport })
})

test('central search opens files, keeps the open file, and honors keyboard rules', async () => {
  await withPage(`${repoPath}/code`, async (page) => {
    await page.getByRole('tab', { name: 'README.html', exact: true }).waitFor()
    await page.getByRole('tab', { name: 'README.html', exact: true }).dblclick()
    const search = page.getByRole('combobox', { name: 'Search requests, history and files' })
    await waitForClientHydration(search)
    await page.getByRole('tab', { name: 'README.html', exact: true }).focus()
    await page.keyboard.press('/')
    await page.waitForFunction(() => document.activeElement?.getAttribute('role') === 'combobox')
    await page.getByRole('radio', { name: 'Files', exact: true }).click()
    await search.fill('src/')
    await page.getByRole('option', { name: 'src/app.ts' }).waitFor()
    await search.focus()
    await page.keyboard.press('Enter')
    await page.locator('pre code').filter({ hasText: 'export function greet' }).waitFor()
    assert.equal(new URL(page.url()).searchParams.get('file'), 'src/app.ts')
    assert.equal(await page.getByRole('tab', { name: 'README.html', exact: true }).count(), 1)
    await search.fill('does-not-exist')
    await page.getByText('No matches.', { exact: true }).waitFor()
    await page.keyboard.press('Escape')
    assert.equal(await search.inputValue(), '')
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
    await page.keyboard.press('/')
    await page.waitForFunction(() => document.activeElement?.getAttribute('role') === 'combobox')
    await search.fill('README')
    await page.getByRole('option', { name: 'README.html' }).waitFor()
    await search.focus()
    await page.keyboard.press('Enter')
    await page.getByRole('tab', { name: 'README.html', exact: true }).waitFor()
    await assertMobileFilesCollapsed(page, 'README.html')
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
