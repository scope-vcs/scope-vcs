import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import { setTimeout as delay } from 'node:timers/promises'
import { cookiesFor, HOSTILE, mark, OID, REQUEST_ID, RUN_ID, startStack } from './server-render-stack.mjs'

let stack
before(async () => {
  stack = await startStack()
  await Promise.all(Object.values(PAGES).map(({ path }) => stack.load(null, path)))
})
after(() => stack?.stop())

const VISITORS = [
  { viewer: 'owner', search: '', view: 'private' },
  { viewer: 'owner', search: 'view=public', view: 'public' },
  { viewer: 'member', search: '', view: 'private' },
  { viewer: 'outsider', search: '', view: 'public' },
  { viewer: null, search: '', view: 'public' },
]
const PAGES = {
  Home: { path: '/acme/app', carries: 'home' },
  Code: { path: '/acme/app/code?file=README.md', carries: 'repoFile' },
  Requests: { path: '/acme/app/requests', carries: 'requestQueue' },
  Discussion: { path: `/acme/app/requests/${REQUEST_ID}`, carries: 'requestDiscussion' },
  Changes: { path: `/acme/app/requests/${REQUEST_ID}/changes`, carries: 'requestDiscussionReference' },
  Update: { path: `/acme/app/updates/${OID}`, carries: 'historyEntry' },
  Runs: { path: '/acme/app/runs', carries: 'githubWorkflowRuns' },
  Run: { path: `/acme/app/runs/${RUN_ID}`, carries: 'githubWorkflowRunDetail' },
  Settings: { path: '/acme/app/settings', carries: 'theme' },
}
const SIGN_IN_TOKEN = /eyJ[\w-]+\.eyJ[\w-]+\.[\w-]+/
const marks = (html) => new Set(html.match(/MARK-\w+-\w+-MARK/g))
const drawnFor = (html) => [...html.matchAll(/scopeDrawnFor\("([^"]*)"\)/g)].map(([, person]) => person)
const carried = (html, resource) => new RegExp(`\\b${resource}:\\$R\\[`).test(html)

async function visit(viewer, path, cookie) {
  const page = await stack.load(viewer, path, undefined, cookie)
  const who = `${viewer ?? 'signed out'} at ${path}`
  assert.doesNotMatch(page.html, SIGN_IN_TOKEN, who)
  const named = new Set([...page.html.matchAll(/\bviewerId:(null|"[^"]*")/g)].map(([, id]) => JSON.parse(id)))
  assert.deepEqual([...named], named.size > 0 ? [viewer] : [], `${who} is attributed to someone else`)
  const leftToBrowser = /\bssr:!1\b/.test(page.html)
  if (leftToBrowser) assert.deepEqual([...named, ...marks(page.html)], [], `${who} is left to the browser but holds data`)
  assert.equal(page.headers.get('cache-control'), leftToBrowser ? null : 'private, no-cache', who)
  assert.deepEqual(drawnFor(page.html), [page.signedInAt], `${who} does not say who it was drawn for`)
  return { ...page, named }
}

for (const [name, { path, carries }] of Object.entries(PAGES)) {
  test(`${name} pages rendered at the same time hold only their own viewer's data`, async () => {
    stack.calls.expect(VISITORS.length)
    const filled = new Set()
    for (let round = 0; round < 3; round++) {
      await Promise.all(VISITORS.map(async (visitor) => {
        const { viewer, search, view } = visitor
        const { html, named, status } = await visit(viewer, search ? `${path}${path.includes('?') ? '&' : '?'}${search}` : path)
        assert.equal(status, 200)
        assert.deepEqual([...marks(html)].filter((found) => ![mark(viewer), mark(viewer, view)].includes(found)), [], `${viewer} viewing as ${view} received someone else's data`)
        if (named.size > 0 && carried(html, 'theme') && carried(html, carries)) filled.add(visitor)
      }))
    }
    assert.deepEqual(filled, new Set(VISITORS))
    assert.deepEqual([...stack.unknown], [])
  })
}

test('a new server opens its first pages signed out before it says it is ready', async () => {
  assert.ok(stack.beforeReady.includes('signed out GET /v1/repos/adamblumoff/scope-vcs/files/content'))
  assert.deepEqual(stack.beforeReady.filter((call) => !call.startsWith('signed out GET ')), [])
})

for (const failure of ['broken', 'silent']) {
  test(`a ${failure} API does not keep a new server from becoming ready`, async () => {
    const starting = await startStack({}, failure)
    try {
      starting.fail(null)
      const { html, status } = await starting.load(null, PAGES.Home.path)
      assert.equal(status, 200)
      assert.ok(carried(html, PAGES.Home.carries))
    } finally {
      await starting.stop()
    }
  })
}

test('a list of repositories says who it was drawn for', async () => {
  stack.calls.expect(1)
  for (const viewer of ['owner', null]) {
    const { html, signedInAt } = await stack.load(viewer, '/acme')
    assert.deepEqual([...marks(html)], [mark(viewer)])
    assert.deepEqual(drawnFor(html), [signedInAt])
  }
})

test('repository text cannot leave the data or markup it is placed in', async () => {
  stack.calls.expect(1)
  for (const { path, carries } of [PAGES.Code, PAGES.Discussion, PAGES.Update, PAGES.Run, { ...PAGES.Changes, carries: 'historyDiff' }]) {
    const { headers, html } = await visit(null, path)
    const nonce = headers.get('content-security-policy').match(/'nonce-([^']+)'/)[1]
    assert.ok(carried(html, carries))
    assert.equal(html.includes('</script><script>globalThis'), false)
    assert.equal(html.includes(HOSTILE.slice(0, 20)), false)
    assert.equal(html.includes('<img src=x'), false)
    for (const [, attributes] of html.matchAll(/<script\b([^>]*)>/g)) assert.ok(attributes.includes(`nonce="${nonce}"`), `a script has no nonce: ${attributes}`)
  }
})

test('a request opened on its changes arrives with its files and code', async () => {
  stack.calls.expect(1)
  const { html } = await visit(null, PAGES.Changes.path)
  const shown = html.slice(0, html.indexOf('$_TSR'))
  assert.ok(carried(html, 'historyDiff'))
  assert.match(shown, /aria-label="fix\.ts diff"/)
  assert.deepEqual(shown.match(/data-kind="\w+" data-line="\d+"/g), ['data-kind="deletion" data-line="1"', 'data-kind="addition" data-line="1"'])
  assert.equal(shown.includes('Loading request changes'), false)
  stack.fail(/\/(timeline|file-diff)$/)
  try {
    const { html: waiting, status } = await visit(null, PAGES.Changes.path)
    assert.equal(status, 200)
    assert.match(waiting, /Loading request changes/)
  } finally {
    stack.fail(null)
  }
})

test('an update, the runs and one run arrive drawn, and wait in the browser when their data is slow', async () => {
  stack.calls.expect(1)
  const drawn = (html) => html.slice(0, html.indexOf('$_TSR'))
  const pages = [PAGES.Update, PAGES.Runs, PAGES.Run]
  const [update, runs, run] = await Promise.all(pages.map(async ({ path }) => drawn((await visit(null, path)).html)))
  assert.ok(marks(update).has(mark(null, 'public')))
  assert.ok(marks(runs).has(mark(null)))
  assert.match(run, new RegExp(`log for ${mark(null)}`))
  stack.fail(/\/(history\/\w+|workflow-runs(\/\d+)?)$/)
  try {
    await Promise.all(pages.map(async ({ carries, path }) => {
      const { html, status } = await visit(null, path)
      assert.equal(status, 200)
      assert.match(drawn(html), /aria-busy="true"/)
      assert.equal(carried(html, carries), false)
    }))
  } finally {
    stack.fail(null)
  }
})

test('a hidden repository answers exactly like one that does not exist', async () => {
  const comparable = ({ html, status }, name) => [status, ...html
    .replaceAll(name, 'NAME')
    .replaceAll(/(nonce=|csp-nonce" content=)"[^"]+"/g, '')
    .replaceAll(/\bu:\d+/g, '')
    .split(/(?<=[>;])/)]
  for (const viewer of [null, 'outsider']) {
    for (const page of ['', '/code', '/requests', `/requests/${REQUEST_ID}`, `/requests/${REQUEST_ID}/changes`, `/updates/${OID}`, '/runs', `/runs/${RUN_ID}`, '/settings']) {
      await stack.load(viewer, `/acme/vault-none${page}`)
      const cookie = cookiesFor(viewer)
      const [kept, none] = await Promise.all(['vault-kept', 'vault-none'].map((name) => visit(viewer, `/acme/${name}${page}`, cookie)))
      assert.deepEqual(comparable(kept, 'vault-kept'), comparable(none, 'vault-none'), `${viewer} ${page}`)
      assert.equal(marks(kept.html).size, 0)
    }
  }
})

for (const failure of ['broken', 'silent']) {
  test(`a ${failure} API leaves the page to the browser`, async () => {
    stack.fail(failure)
    try {
      for (const { path } of [PAGES.Home, PAGES.Discussion]) {
        const { html, status } = await visit(null, path)
        assert.equal(status, 200)
        assert.match(html, /data-slot="pending-surface"/)
        assert.doesNotMatch(html, /ECONNREFUSED|database\.internal/)
      }
    } finally {
      stack.fail(null)
    }
  })
}

test('API calls end with the page that made them', { timeout: 30_000 }, async () => {
  const ended = async (why) => {
    for (let wait = 0; stack.open.size > 0 && wait < 20; wait++) await delay(50)
    assert.deepEqual([...stack.open], [], why)
  }
  try {
    stack.fail('silent')
    await visit(null, PAGES.Home.path)
    await ended('the summary outlived a page left to the browser')
    stack.fail(/\/(files|home\/effective)$/)
    await visit(null, PAGES.Home.path)
    await ended('a slow part outlived a page sent without it')
    const leaving = new AbortController()
    const abandoned = stack.load(null, PAGES.Home.path, leaving.signal)
    while (stack.open.size === 0) await delay(5)
    leaving.abort()
    await assert.rejects(abandoned)
    await ended('a call outlived a visitor who left')
  } finally {
    stack.fail(null)
  }
})

test('any setting but server turns server rendering off', async () => {
  const off = await startStack({ SCOPE_RENDER_REPO_PAGES: ' Browser ' })
  try {
    const { headers, html, status } = await off.load(null, PAGES.Home.path)
    assert.equal(status, 200)
    assert.match(html, /data-slot="pending-surface"/)
    assert.equal(marks(html).size, 0)
    assert.equal(headers.get('cache-control'), null)
  } finally {
    await off.stop()
  }
})

test('standard home carries requests for everyone and runs only for eligible viewers', async () => {
  stack.calls.expect(1)
  for (const { viewer, search, view } of [...VISITORS, { viewer: 'limited', view: 'public' }]) {
    const { html } = await visit(viewer, '/acme/plain' + (search ? '?' + search : ''))
    assert.ok(carried(html, 'requestQueue'))
    assert.equal(carried(html, 'homeRuns'), view === 'private')
    assert.equal(html.includes('href="/acme/plain/runs"'), view === 'private')
    assert.doesNotMatch(html, /Weekly merges/)
  }
})

test('Peaks renders with the owner queue and stays out of other views and local previews', async () => {
  stack.calls.expect(1)
  const path = '/adamblumoff/scope-vcs'
  const { html } = await visit('owner', path)
  assert.match(html, /Weekly merges/)
  assert.match(html, /Standard home/)
  assert.ok(carried(html, 'requestQueue'))
  for (const [viewer, suffix] of [['owner', '?view=public'], ['owner', '?preview=home'], ['member', ''], [null, '']]) {
    const other = await visit(viewer, path + suffix)
    assert.doesNotMatch(other.html, /Weekly merges|2026-11-23/)
  }
})

test('a long Markdown file is served formatted, and one past the limits as plain text', { timeout: 60_000 }, async () => {
  const formatted = async () => /<h2 [^>]*id="markdown-part-59"/.test((await visit(null, '/acme/long/code?file=README.md')).html)
  while (!await formatted()) await delay(100)
  assert.ok(/<pre[^>]*>.*the last word/s.test((await visit(null, '/acme/heavy/code?file=README.md')).html))
})
