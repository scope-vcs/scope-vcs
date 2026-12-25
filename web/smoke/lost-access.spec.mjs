import assert from 'node:assert/strict'
import { test } from 'node:test'
import { repo, repoPath, withPage } from './browser-smoke.mjs'
import { controlRepositoryEvents } from './repo-refresh-smoke.mjs'
import { serverFunctionName } from './server-functions-smoke.mjs'
import { within } from './within.mjs'

test('a lost sign-in keeps the page, and lost access replaces it once and stops asking', async () => {
  let emit
  let answer = null
  let asks = 0
  const prepare = async (page) => {
    emit = await controlRepositoryEvents(page)
    await page.route('**/_serverFn/**', async (route) => {
      if (!answer || !serverFunctionName(route.request()).startsWith('loadRepoLiveState_')) return route.continue()
      asks += 1
      return answer(route)
    })
  }
  await withPage(`${repoPath}/code`, async (page) => {
    const files = page.getByLabel('Repository file navigator').getByRole('heading', { name: 'Files', exact: true })
    await files.waitFor()
    const recovered = new Promise((resolve) => {
      answer = async (route) => {
        if (asks > 1) resolve()
        return asks > 1 ? route.continue() : route.fulfill({
          body: 'Sign in required.', contentType: 'text/plain', headers: { 'x-scope-sign-in-required': '1' }, status: 401,
        })
      }
    })
    await emit({ RepositoryChanged: { reason: 'repo-changed' } })
    await within(recovered, 10_000, 'the page never asked again after a lost sign-in')
    assert.equal(asks, 2)
    await files.waitFor()

    asks = 0
    answer = (route) => route.continue({ url: route.request().url().replaceAll(repo.split('/')[1], 'no-such-repository') })
    await emit({ RepositoryChanged: { reason: 'repo-changed' } })
    await page.getByRole('heading', { name: 'We couldn’t open this page' }).waitFor()
    assert.equal(await page.getByLabel('Repository file navigator').count(), 0)
    for (let trip = 0; trip < 20; trip += 1) await page.evaluate(() => fetch('/readyz').then((response) => response.text()))
    assert.ok(asks <= 3, `${asks} asks after one refusal`)

    answer = null
    await page.reload()
    await files.waitFor()
  }, { prepare })
})
