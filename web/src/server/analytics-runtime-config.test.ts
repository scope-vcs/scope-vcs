import assert from 'node:assert/strict'
import test from 'node:test'
import { getAnalyticsServerConfig } from './analytics-runtime-config'

const enabled = {
  POSTHOG_PROJECT_TOKEN: ' phc_public ',
  SCOPE_ANALYTICS_ENVIRONMENT: 'production',
  SCOPE_ANALYTICS_ORIGIN: 'https://scopevcs.com',
  SCOPE_ANALYTICS_RELEASE: ' abc123 ',
}
const enabledConfig = {
  environment: 'production',
  release: 'abc123',
  token: 'phc_public',
  upstreamUrl: 'https://us.i.posthog.com/e/',
}

test('enables delivery only at the configured origin', () => {
  assert.deepEqual(
    getAnalyticsServerConfig('https://scopevcs.com/e/config', enabled),
    enabledConfig,
  )
  assert.equal(
    getAnalyticsServerConfig('https://preview.scopevcs.com/e/config', enabled),
    null,
  )
})

test('enables the HTTPS origin behind Railway TLS termination', () => {
  const railway = {
    ...enabled,
    RAILWAY_ENVIRONMENT_ID: 'railway-env',
    RAILWAY_ENVIRONMENT_NAME: 'production',
  }
  assert.deepEqual(
    getAnalyticsServerConfig('http://scopevcs.com/e/config', railway),
    enabledConfig,
  )
  assert.equal(getAnalyticsServerConfig('http://scopevcs.com/e/config', enabled), null)
})

test('defaults analytics off when runtime configuration is incomplete or invalid', () => {
  assert.equal(getAnalyticsServerConfig('https://scopevcs.com/e/config', {}), null)
  assert.equal(getAnalyticsServerConfig('https://scopevcs.com/e/config', {
    ...enabled,
    SCOPE_ANALYTICS_ENVIRONMENT: 'staging',
  }), null)
  assert.equal(getAnalyticsServerConfig('https://scopevcs.com/e/config', {
    ...enabled,
    SCOPE_ANALYTICS_ORIGIN: 'https://scopevcs.com/app',
  }), null)
  for (const host of ['ftp://eu.i.posthog.com', 'not a url', 'https://user:secret@eu.i.posthog.com', 'https://eu.i.posthog.com/?x=1']) {
    assert.equal(getAnalyticsServerConfig('https://scopevcs.com/e/config', {
      ...enabled,
      POSTHOG_HOST: host,
    }), null, host)
  }
})

test('delivers captures to the configured PostHog host', () => {
  for (const [host, upstreamUrl] of [
    [' https://eu.i.posthog.com/ ', 'https://eu.i.posthog.com/e/'],
    ['http://posthog.internal:8000/ingest//', 'http://posthog.internal:8000/ingest/e/'],
  ] as const) {
    assert.equal(getAnalyticsServerConfig('https://scopevcs.com/e/config', {
      ...enabled,
      POSTHOG_HOST: host,
    })?.upstreamUrl, upstreamUrl, host)
  }
})

test('prevents a production destination from being enabled in Railway staging', () => {
  assert.equal(getAnalyticsServerConfig('https://scopevcs.com/e/config', {
    ...enabled,
    RAILWAY_ENVIRONMENT_NAME: 'staging',
  }), null)

  assert.deepEqual(getAnalyticsServerConfig('https://test.scopevcs.com/e/config', {
    ...enabled,
    RAILWAY_ENVIRONMENT_NAME: 'staging',
    SCOPE_ANALYTICS_ENVIRONMENT: 'test',
    SCOPE_ANALYTICS_ORIGIN: 'https://test.scopevcs.com',
  }), {
    environment: 'test',
    release: 'abc123',
    token: 'phc_public',
    upstreamUrl: 'https://us.i.posthog.com/e/',
  })
})

test('prevents a test destination from being enabled in Railway production', () => {
  assert.equal(getAnalyticsServerConfig('https://scopevcs.com/e/config', {
    ...enabled,
    RAILWAY_ENVIRONMENT_NAME: 'production',
    SCOPE_ANALYTICS_ENVIRONMENT: 'test',
  }), null)
})
