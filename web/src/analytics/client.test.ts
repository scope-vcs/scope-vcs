import assert from 'node:assert/strict'
import test from 'node:test'
import { AnalyticsClient } from './client'
import { analyticsEventContext, applyAnalyticsIdentityTransition, registerAnalyticsEventContext } from './client-identity'
import { pageViewProperties } from './privacy'

const homePageView = () => pageViewProperties(
  { name: 'home', path: '/' },
  { origin: 'https://scopevcs.com', referrer: '', search: '' },
)

test('real client keeps person profiles off, delivers events queued before logout, and stores nothing', async () => {
  const storage = new Map<string, string>()
  const captured: CapturedEvent[] = []
  const restore = browserGlobals(storage, { doNotTrack: '0' }, async (_input, init) => {
    captured.push(capturedEvent(init?.body))
    return Response.json({ status: 1 })
  })
  try {
    const context = analyticsEventContext({ environment: 'test', release: 'web-abc123' })
    const client = new AnalyticsClient('https://scopevcs.com')
    registerAnalyticsEventContext(client, context)
    const anonymousId = client.get_distinct_id()
    client.capture('$pageview', homePageView())
    applyAnalyticsIdentityTransition(client, 'scope_usr_one', context)
    client.capture('$pageview', homePageView())
    applyAnalyticsIdentityTransition(client, null, context)
    const afterLogout = client.get_distinct_id()
    assert.notEqual(afterLogout, anonymousId)
    client.capture('$pageview', homePageView())
    client.capture('diagnostics:frontend_error', {
      error_kind: 'type_error',
      error_origin: 'promise',
      release: 'web-original',
      route_name: 'request_changes',
    }, '2026-10-08T18:00:00.000Z')
    await until(() => captured.length === 4)
    assert.deepEqual(captured.map(value => [value.event, value.properties.distinct_id, value.properties.$user_id]), [
      ['$pageview', anonymousId, undefined],
      ['$pageview', 'scope_usr_one', 'scope_usr_one'],
      ['$pageview', afterLogout, undefined],
      ['diagnostics:frontend_error', afterLogout, undefined],
    ])
    for (const event of captured) {
      assert.equal(event.properties.$process_person_profile, false)
      assert.equal(event.properties.token, undefined)
      assert.equal(event.properties.environment, 'test')
      assert.equal(event.properties.source, 'browser')
    }
    assert.equal(captured.at(2)?.properties.release, 'web-abc123')
    const errorEvent = captured.at(3)
    assert.ok(errorEvent)
    assert.equal(errorEvent.timestamp, '2026-10-08T18:00:00.000Z')
    assert.equal(errorEvent.properties.release, 'web-original')
    assert.equal(storage.size, 0)
  } finally {
    restore()
  }
})

test('switching accounts attributes later events to the new user', async () => {
  const captured: CapturedEvent[] = []
  const restore = browserGlobals(new Map(), { doNotTrack: '0' }, async (_input, init) => {
    captured.push(capturedEvent(init?.body))
    return Response.json({ status: 1 })
  })
  try {
    const context = analyticsEventContext({ environment: 'test', release: 'web-abc123' })
    const client = new AnalyticsClient('https://scopevcs.com')
    registerAnalyticsEventContext(client, context)
    client.capture('unexpected_event')
    applyAnalyticsIdentityTransition(client, 'scope_usr_one', context)
    client.capture('$pageview', homePageView())
    applyAnalyticsIdentityTransition(client, 'scope_usr_two', context)
    client.capture('$pageview', homePageView())
    await until(() => captured.length >= 2)
    assert.deepEqual(captured.map(value => value.event), ['$pageview', '$pageview'])
    assert.deepEqual(captured.map(value => value.properties.distinct_id), ['scope_usr_one', 'scope_usr_two'])
    const secondUserView = captured.at(1)
    assert.ok(secondUserView)
    assert.equal(secondUserView.properties.environment, 'test')
    assert.equal(secondUserView.properties.release, 'web-abc123')
    assert.equal(secondUserView.properties.source, 'browser')
  } finally {
    restore()
  }
})

for (const [name, preference] of [
  ['DNT', { doNotTrack: '1' }],
  ['GPC', { doNotTrack: '0', globalPrivacyControl: true }],
] as const) {
  test(`${name} prevents capture and identity storage`, () => {
    const storage = new Map<string, string>()
    let requests = 0
    const restore = browserGlobals(storage, preference, async () => {
      requests++
      return Response.json({ status: 1 })
    })
    try {
      const client = new AnalyticsClient('https://scopevcs.com')
      client.capture('$pageview', homePageView())
      client.identify('scope_usr_one')
      client.capture('$pageview', homePageView())
      assert.equal(requests, 0)
      assert.equal(storage.size, 0)
    } finally {
      restore()
    }
  })
}

type CapturedEvent = {
  event: string
  properties: Record<string, unknown>
  timestamp: unknown
}

function capturedEvent(body: BodyInit | null | undefined): CapturedEvent {
  assert.ok(typeof body === 'string')
  const parsed: unknown = JSON.parse(body)
  assert.ok(isRecord(parsed) && typeof parsed.event === 'string' && isRecord(parsed.properties))
  return { event: parsed.event, properties: parsed.properties, timestamp: parsed.timestamp }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function browserGlobals(
  storage: Map<string, string>,
  navigator: { doNotTrack: string; globalPrivacyControl?: boolean },
  fetcher: typeof fetch,
) {
  const globals = ['window', 'navigator', 'localStorage', 'fetch'] as const
  const previous = globals.map(name => Object.getOwnPropertyDescriptor(globalThis, name))
  const window = new EventTarget()
  Object.defineProperty(globalThis, 'window', { configurable: true, value: window })
  Object.defineProperty(globalThis, 'navigator', { configurable: true, value: navigator })
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
    removeItem: (key: string) => storage.delete(key),
  } })
  Object.defineProperty(globalThis, 'fetch', { configurable: true, value: fetcher })
  return () => globals.forEach((name, index) => {
    const descriptor = previous[index]
    if (descriptor) Object.defineProperty(globalThis, name, descriptor)
    else Reflect.deleteProperty(globalThis, name)
  })
}

async function until(condition: () => boolean) {
  const deadline = Date.now() + 2_000
  while (!condition()) {
    assert.ok(Date.now() < deadline)
    await new Promise(resolve => setTimeout(resolve, 10))
  }
}
