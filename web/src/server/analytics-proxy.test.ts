import assert from 'node:assert/strict'
import test from 'node:test'
import { proxyAnalyticsCapture } from './analytics-proxy'

const ignoreDelivery = () => {}
const config = {
  environment: 'test' as const,
  release: null,
  token: 'phc_fixture',
  upstreamUrl: 'https://eu.i.posthog.com/e/',
}
const payload = JSON.stringify({
  event: '$pageview', uuid: 'event-id',
  properties: { distinct_id: 'visitor', route_name: 'home' },
})

test('forwards a sanitized browser event without application headers or query overrides', async () => {
  let received: Request | undefined
  const observations: unknown[] = []

  const response = await proxyAnalyticsCapture(new Request(
    'https://test.scopevcs.com/e/e/?ip=1&_=123',
    {
      body: payload,
      headers: {
        authorization: 'Bearer application-secret',
        'content-type': 'application/json',
        cookie: '__session=application-secret',
        referer: 'https://scopevcs.com/private?token=secret',
        'x-forwarded-for': '203.0.113.10',
      },
      method: 'POST',
    },
  ), config, {
    fetchUpstream: async (input, init) => {
      received = new Request(input, init)
      return new Response('{"status":1}', {
        headers: { 'content-type': 'application/json', 'x-internal': 'secret' },
        status: 202,
      })
    },
    observeDelivery: (observation) => observations.push(observation),
  })

  assert.equal(response.status, 202)
  assert.equal(response.headers.get('cache-control'), 'no-store')
  assert.equal(response.headers.get('x-internal'), null)
  assert.ok(received)
  assert.equal(received.url, 'https://eu.i.posthog.com/e/')
  assert.equal(received.headers.get('authorization'), null)
  assert.equal(received.headers.get('cookie'), null)
  assert.equal(received.headers.get('referer'), null)
  assert.equal(received.headers.get('x-forwarded-for'), null)
  assert.equal(received.headers.get('content-encoding'), null)
  assert.deepEqual(
    await received.json(),
    {
      event: '$pageview', uuid: 'event-id', properties: {
        distinct_id: 'visitor', route_name: 'home', $current_url: 'https://test.scopevcs.com/',
        $host: 'test.scopevcs.com', $pathname: '/', $geoip_disable: true,
        $process_person_profile: false,
        token: 'phc_fixture', environment: 'test', release: null, source: 'browser',
      },
    },
  )
  assert.equal(observations.length, 1)
  const observation = observations[0] as { durationMs: number; status: number }
  assert.equal(observation.status, 202)
  assert.ok(observation.durationMs >= 0)
})

test('returns the upstream status without retrying', async () => {
  let attempts = 0
  const response = await proxyAnalyticsCapture(new Request(
    'https://test.scopevcs.com/e/e/',
    { body: payload, method: 'POST' },
  ), config, {
    fetchUpstream: async () => {
      attempts += 1
      return new Response('rate limited', { status: 429 })
    },
    observeDelivery: ignoreDelivery,
  })

  assert.equal(attempts, 1)
  assert.equal(response.status, 429)
  assert.equal(await response.text(), 'rate limited')
})

test('maps an upstream transport failure without exposing its error', async () => {
  const response = await proxyAnalyticsCapture(new Request(
    'https://test.scopevcs.com/e/e/',
    { body: payload, method: 'POST' },
  ), config, {
    fetchUpstream: async () => {
      throw new Error('stub secret')
    },
    observeDelivery: ignoreDelivery,
  })

  assert.equal(response.status, 502)
  assert.equal(await response.text(), 'Analytics upstream unavailable.')
})

