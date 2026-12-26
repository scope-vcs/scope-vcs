import assert from 'node:assert/strict'
import { test } from 'node:test'
import { runInNewContext } from 'node:vm'
import { pagePersonScript } from './page-person'
import { drawnForScript } from './sign-in-times'

function drawPage({ browserCookies, serverCookies, nonce = 'fresh', askedAfter, arrivedBy = askedAfter ? 'reload' : 'navigate', drawnBefore = false, online = true, storage = 'works' }: {
  browserCookies: string
  serverCookies: string
  nonce?: string
  askedAfter?: string
  arrivedBy?: 'navigate' | 'back_forward' | 'reload'
  drawnBefore?: boolean
  online?: boolean
  storage?: 'works' | 'full' | 'refused'
}) {
  const seen = { reloads: 0, offers: 0, state: askedAfter ? { scopeAskedAfter: askedAfter } : null as object | null }
  const refuse = () => { throw new Error('storage') }
  const window = {
    Array, Set, Object,
    addEventListener: () => {},
    document: {
      body: { hidden: false },
      cookie: browserCookies,
      currentScript: { nonce },
      documentElement: { append: () => { seen.offers++ } },
      createElement: () => ({ addEventListener: () => {}, append: () => {}, showModal: () => {} }),
    },
    history: {
      get state() { return seen.state },
      replaceState: (state: object) => { seen.state = state },
    },
    navigator: { onLine: online },
    performance: { getEntriesByType: () => [{ type: arrivedBy }] },
    location: { reload: () => { seen.reloads++ } },
    sessionStorage: {
      getItem: storage === 'refused' ? refuse : () => drawnBefore ? '1' : null,
      setItem: storage === 'works' ? () => {} : refuse,
    },
    setTimeout: () => 0,
    stop: () => {},
  }
  runInNewContext(`var window = globalThis;${pagePersonScript};${drawnForScript(serverCookies)};scopeDrawnOnce()`, window)
  return { ...seen, hidden: window.document.body.hidden }
}

const cookieHeaders = [
  '',
  'theme=dark',
  '__client_uat=0; __client_uat_AbC1=0',
  '__client_uat=1700000000',
  '__client_uat=1700000000; __client_uat_AbC1=1700000000; __session=x',
  '__client_uat_B=1700000005; other=1; __client_uat_A=1700000001',
  '__client_uat=a%20b%22%3C; __client_uat_A="quoted=value"',
  '__client_uat=</script><script>alert(1)</script>',
  '__client_uat=',
]

test('the server and the browser read the same person from the same cookies', () => {
  for (const cookies of cookieHeaders) {
    assert.equal(drawPage({ browserCookies: cookies, serverCookies: cookies }).reloads, 0, cookies)
    assert.doesNotMatch(drawnForScript(cookies), /</)
  }
})

test('a page drawn for someone else is hidden and asked for again even without a record of it', () => {
  for (const storage of ['works', 'full', 'refused'] as const) {
    const page = drawPage({ browserCookies: '__client_uat=0', serverCookies: '__client_uat=5', storage })
    assert.deepEqual([page.hidden, page.reloads], [true, 1], storage)
  }
})

test('a page is asked for again once, whatever answers', () => {
  const someoneElse = { browserCookies: '__client_uat=6', serverCookies: '__client_uat=5' }
  const samePerson = { browserCookies: '__client_uat=5', serverCookies: '__client_uat=5' }
  const seen = ({ hidden, offers, reloads }: ReturnType<typeof drawPage>) => ({ hidden, offers, reloads })
  assert.deepEqual(seen(drawPage({ ...samePerson, nonce: 'stored', askedAfter: 'stored', drawnBefore: true })), { hidden: false, offers: 0, reloads: 0 })
  assert.deepEqual(seen(drawPage({ ...someoneElse, nonce: 'stored', askedAfter: 'stored', drawnBefore: true })), { hidden: true, offers: 1, reloads: 0 })
  assert.deepEqual(seen(drawPage({ ...someoneElse, nonce: 'fresh', askedAfter: 'stored' })), { hidden: false, offers: 0, reloads: 0 })
})

test('an offline reload cannot vouch for a newer stored copy', () => {
  const page = drawPage({ browserCookies: '__client_uat=0', serverCookies: '__client_uat=5', nonce: 'newer', askedAfter: 'older', online: false })
  assert.deepEqual([page.hidden, page.offers, page.reloads], [true, 1, 0])
})

test('a note left by an unfinished reload does not vouch for a newer stored copy', () => {
  const page = drawPage({ browserCookies: '__client_uat=0', serverCookies: '__client_uat=5', nonce: 'newer', askedAfter: 'older', arrivedBy: 'back_forward' })
  assert.deepEqual([page.hidden, page.reloads, JSON.stringify(page.state)], [true, 1, '{"scopeAskedAfter":"newer"}'])
})
