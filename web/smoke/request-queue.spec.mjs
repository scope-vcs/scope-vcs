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
    await page.getByRole('complementary', { name: 'Requests workspace' }).waitFor()
    assert.equal(await page.getByRole('heading', { level: 2, name: /^your work$/i }).count(), 0)
    await page.getByText('You’re caught up.', { exact: true }).waitFor()
    assert.equal(await page.getByRole('button', { name: /Set aside/ }).count(), 0)
    assert.equal(await page.getByRole('button', { name: /Unclaimed/ }).count(), 0)
    assert.equal(await page.getByRole('button', { name: /Done/ }).count(), 0)
  })
})

test('global search finds open asks by handle and by text', async () => {
  await withPage(`${requestRepoPath}/requests`, async (page) => {
    const search = page.getByRole('combobox', { name: 'Search requests, history and files' })
    const asks = page.getByRole('group', { name: /^Asks/ })
    await search.fill('r-1')
    await asks.getByRole('option', { name: /Login times out after 30 seconds on slow connections/ }).waitFor()
    await search.fill('slow connections')
    await asks.getByRole('option', { name: /Login times out after 30 seconds on slow connections/ }).click()
    await page.waitForURL(/\/requests\/req_demo_asked$/)
    await search.fill('r-61')
    await page.getByRole('group', { name: /^Requests/ }).getByRole('option', { name: /Billing settings stay light in dark mode/ }).click()
    await page.waitForURL(/\/requests\/req_demo_asked_duplicate$/)
  })
})
