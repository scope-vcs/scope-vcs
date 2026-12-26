import assert from 'node:assert/strict'
import { test } from 'node:test'
import { requestRepoPath, withPage } from './browser-smoke.mjs'
import { controlRepositoryEvents } from './repo-refresh-smoke.mjs'
import { serverFunctionName } from './server-functions-smoke.mjs'

test('a request keeps its comments when the reader’s access changes while it is open', async () => {
  let emit
  let changed = false
  await withPage(`${requestRepoPath}/requests/req_demo_ready`, async (page) => {
    const comments = page.getByRole('region', { name: 'Request discussion' }).getByRole('article')
    await comments.first().waitFor()
    const before = await comments.count()
    changed = true
    await Promise.all([
      page.waitForResponse((response) => serverFunctionName(response.request()).startsWith('loadRequestDiscussionPage_')),
      emit({ RepositoryChanged: { reason: 'repo-changed' } }),
    ])
    await comments.first().waitFor()
    assert.equal(await comments.count(), before)
  }, { prepare: async (page) => {
    emit = await controlRepositoryEvents(page)
    await page.route('**/_serverFn/**', async (route) => {
      if (!changed || !serverFunctionName(route.request()).startsWith('loadRepoLiveState_')) return route.continue()
      const response = await route.fetch()
      return route.fulfill({ response, body: grantPush(await response.text()) })
    })
  } })
})

test('a request says why its changes cannot load', async () => {
  await withPage(`${requestRepoPath}/requests/req_demo_ready`, async (page) => {
    await page.locator('a[href$="/req_demo_ready/changes"]').first().click()
    await page.getByText('request not found', { exact: true }).waitFor()
  }, { prepare: (page) => page.route('**/_serverFn/**', (route) => {
    if (!serverFunctionName(route.request()).startsWith('loadRevisions_')) return route.continue()
    return route.continue({ url: route.request().url().replaceAll('req_demo_ready', 'req_demo_missing') })
  }) })
})

test('a request opened on its changes loads its discussion once someone goes to it', async () => {
  let discussionLoads = 0
  await withPage(`${requestRepoPath}/requests/req_demo_ready/changes`, async (page) => {
    const comment = page.getByRole('region', { name: 'Request discussion' }).getByRole('article').first()
    await page.getByRole('link', { name: 'Discussion', exact: true }).first().click()
    await comment.waitFor()
    await page.goBack()
    await comment.waitFor({ state: 'detached' })
    await page.goForward()
    await comment.waitFor()
    assert.equal(discussionLoads, 1)
  }, { prepare: (page) => page.on('request', (request) => {
    if (serverFunctionName(request)?.startsWith('loadRequestDiscussionPage_')) discussionLoads += 1
  }) })
})

function grantPush(body) {
  return JSON.stringify(JSON.parse(body, (_key, value) => {
    const at = value?.k?.indexOf?.('can_push') ?? -1
    if (at >= 0) value.v[at] = { t: 2, s: value.v[at].s === 2 ? 3 : 2 }
    return value
  }))
}
