import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  assertCurrentRepoSection,
  repoPath,
  requestRepoPath,
  withPage,
} from './browser-smoke.mjs'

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

test('global search finds open asks by handle and by text', async () => {
  await withPage(`${requestRepoPath}/requests`, async (page) => {
    const firstRequest = page.locator('main a[href*="/requests/req_"]').first()
    const originalHref = await firstRequest.getAttribute('href')
    const search = page.getByRole('combobox', { name: 'Search requests, history and files' })
    const asks = page.getByRole('group', { name: /^Asks/ })
    await search.fill('r-1')
    await asks.getByRole('option', { name: /Login times out after 30 seconds on slow connections/ }).waitFor()
    await search.fill('slow connections')
    await asks.getByRole('option', { name: /Login times out after 30 seconds on slow connections/ }).click()
    await page.waitForURL(/\/requests\/req_demo_asked$/)
    const task = page.getByRole('region', { name: 'Help with this request' })
    await task.getByText('Preview the agent task').click()
    assert.equal(await page.getByText('Feedback wanted').count(), 0)
    assert.match(await task.innerText(), /Session check failed/)
    await search.fill('r-61')
    await page.getByRole('group', { name: /^Requests/ }).getByRole('option', { name: /Billing settings stay light in dark mode/ }).click()
    await page.waitForURL(/\/requests\/req_demo_asked_duplicate$/)
    const filter = page.getByRole('searchbox', { name: 'Search requests', exact: true })
    await filter.fill('no-such-title')
    await page.getByText('No matching requests.').waitFor()
    await page.setViewportSize({ width: 390, height: 844 })
    const back = page.getByRole('navigation', { name: 'Request navigation' }).getByRole('link', { name: 'Requests' })
    await back.press('/')
    assert.equal(await search.evaluate((element) => element === document.activeElement), true)
    await page.keyboard.press('Escape')
    await back.click()
    await page.waitForURL((url) => url.pathname === `${requestRepoPath}/requests`)
    await firstRequest.waitFor()
    assert.equal(await firstRequest.getAttribute('href'), originalHref)
  })
})
