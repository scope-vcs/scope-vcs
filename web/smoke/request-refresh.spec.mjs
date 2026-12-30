import assert from 'node:assert/strict'
import { test } from 'node:test'
import { requestRepoPath, withPage } from './browser-smoke.mjs'
import { countDraws } from './count-draws.mjs'
import { controlRepositoryEvents } from './repo-refresh-smoke.mjs'
import { serverFunctionName } from './server-functions-smoke.mjs'

const LONG_DISCUSSION = 40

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

test('opening a request shows a discussion that already arrived without a placeholder', async () => {
  let discussionArrived
  const discussion = new Promise((resolve) => { discussionArrived = resolve })
  await withPage(`${requestRepoPath}/requests`, async (page) => {
    await openFromList(page)
    const draws = await page.evaluate(() => globalThis.__scopeDraws)
    assert.ok(draws.RequestDiscussionThread > 0)
    assert.equal(draws.RequestDiscussionPending, undefined)
  }, { prepare: async (page) => {
    await page.addInitScript(countDraws)
    await page.route('**/_serverFn/**', async (route) => {
      const name = serverFunctionName(route.request())
      if (name.startsWith('loadRequestDiscussionPage_')) {
        await route.fulfill({ response: await route.fetch() })
        await page.evaluate(() => new Promise((resolve) => { requestAnimationFrame(() => requestAnimationFrame(resolve)) }))
        return discussionArrived()
      }
      if (name.startsWith('loadRequestState')) await discussion
      return route.continue()
    })
  } })
})

test('a refresh keeps the open discussion in place', async () => {
  await withPage(`${requestRepoPath}/requests`, async (page) => {
    const comment = await openFromList(page)
    const opened = await comment.elementHandle()
    await page.evaluate(() => globalThis.__TSR_ROUTER__.invalidate({ sync: true }))
    assert.equal(await opened.evaluate((element) => element.isConnected), true)
  })
})

async function openFromList(page) {
  const comment = page.getByRole('region', { name: 'Request discussion' }).getByRole('article').first()
  await page.evaluate(() => { globalThis.__TSR_ROUTER__.options.defaultPendingMs = Infinity })
  await page.locator('a[href$="/requests/req_demo_ready"]').first().click()
  await comment.waitFor()
  return comment
}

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

test('Back returns to the comment being read in a discussion of long comments', async () => {
  await withPage(`${requestRepoPath}/requests/req_demo_ready/changes`, async (page) => {
    await page.getByRole('link', { name: 'Discussion', exact: true }).first().click()
    const comments = page.getByRole('region', { name: 'Request discussion' }).getByRole('article')
    await comments.first().waitFor()
    await comments.nth(3).evaluate((comment) => new Promise((resolve) => {
      document.addEventListener('scroll', resolve, { capture: true, once: true })
      comment.scrollIntoView()
    }))
    const place = () => comments.nth(3).evaluate((comment) => Math.round(comment.getBoundingClientRect().top))
    const before = await place()
    await page.locator('a[href$="/req_demo_ready/changes"]').first().evaluate((link) => link.click())
    await comments.first().waitFor({ state: 'detached' })
    await page.goBack()
    await comments.first().waitFor()
    await page.waitForFunction(() => document.getElementById('main-content').scrollTop > 0)
    assert.equal(await place(), before)
  }, { viewport: { width: 375, height: 760 }, prepare: (page) => page.route('**/_serverFn/**', async (route) => {
    if (!serverFunctionName(route.request()).startsWith('loadRequestDiscussionPage_')) return route.continue()
    const response = await route.fetch()
    return route.fulfill({ response, body: lengthenComments(await response.text()) })
  }) })
})

test('a screen reader reaches every comment of a long discussion, on screen or not', async () => {
  await withPage(`${requestRepoPath}/requests/req_demo_ready/changes`, async (page) => {
    const comments = page.getByRole('region', { name: 'Request discussion' }).getByRole('article')
    const session = await page.context().newCDPSession(page)
    const unread = async () => {
      await comments.nth(LONG_DISCUSSION - 1).waitFor()
      const missing = new Set(Array.from({ length: LONG_DISCUSSION }, (_, index) => `Comment number ${index}`))
      for (let frame = 0; missing.size > 0 && frame < 600; frame++) {
        await page.evaluate(() => new Promise((resolve) => { requestAnimationFrame(resolve) }))
        const { nodes } = await session.send('Accessibility.getFullAXTree')
        for (const { name } of nodes) missing.delete(name?.value)
      }
      return [...missing]
    }
    await page.getByRole('link', { name: 'Discussion', exact: true }).first().click()
    assert.deepEqual(await unread(), [])
    await page.locator('a[href$="/req_demo_ready/changes"]').first().evaluate((link) => link.click())
    await comments.first().waitFor({ state: 'detached' })
    await page.goBack()
    assert.deepEqual(await unread(), [])
  }, { prepare: (page) => page.route('**/_serverFn/**', async (route) => {
    if (!serverFunctionName(route.request()).startsWith('loadRequestDiscussionPage_')) return route.continue()
    const response = await route.fetch()
    return route.fulfill({ response, body: repeatComment(await response.text()) })
  }) })
})

test('Back returns to the place a reader scrolled to before the scripts loaded', async () => {
  const place = 150
  await withPage(`${requestRepoPath}/requests/req_demo_ready`, async (page) => {
    const top = () => page.evaluate(() => document.getElementById('main-content').scrollTop)
    assert.equal(await top(), place)
    await page.locator('a[href$="/req_demo_ready/changes"]').first().evaluate((link) => link.click())
    await page.waitForFunction(() => globalThis.__TSR_ROUTER__.state.resolvedLocation.pathname.endsWith('/changes'))
    await page.goBack()
    await page.waitForFunction(() => !globalThis.__TSR_ROUTER__.state.resolvedLocation.pathname.endsWith('/changes'))
    assert.equal(await top(), place)
  }, { viewport: { width: 375, height: 400 }, prepare: async (page) => {
    let scrolled
    await page.route('**/*', async (route) => {
      if (route.request().resourceType() === 'script') await (scrolled ??= scrollBeforeScripts(page, place))
      return route.continue()
    })
  } })
})

async function scrollBeforeScripts(page, place) {
  await page.waitForFunction((place) => {
    const container = document.getElementById('main-content')
    if (container) container.scrollTop = place
    return container?.scrollTop === place
  }, place)
  await page.evaluate(() => new Promise((resolve) => { requestAnimationFrame(() => requestAnimationFrame(resolve)) }))
}

function repeatComment(body) {
  return JSON.stringify(JSON.parse(body, (_key, value) => {
    const comment = Array.isArray(value) ? value.find((item) => item?.p?.k?.includes('opened_position')) : undefined
    if (!comment) return value
    return Array.from({ length: LONG_DISCUSSION }, (_, index) => {
      const copy = JSON.parse(JSON.stringify(comment).replaceAll('"i":', `"i":${index + 1}000`))
      const unique = { id: `discussion_${index}`, client_discussion_id: `comment_${index}`, body_markdown: `Comment number ${index}` }
      for (const [key, text] of Object.entries(unique)) copy.p.v[copy.p.k.indexOf(key)] = { t: 1, s: text }
      return copy
    })
  }))
}

function lengthenComments(body) {
  return JSON.stringify(JSON.parse(body, (_key, value) => {
    const at = value?.k?.includes?.('opened_position') ? value.k.indexOf('body_markdown') : -1
    if (at >= 0) value.v[at] = { t: 1, s: 'A long comment to read. '.repeat(120) }
    return value
  }))
}

function grantPush(body) {
  return JSON.stringify(JSON.parse(body, (_key, value) => {
    const at = value?.k?.indexOf?.('can_push') ?? -1
    if (at >= 0) value.v[at] = { t: 2, s: value.v[at].s === 2 ? 3 : 2 }
    return value
  }))
}
