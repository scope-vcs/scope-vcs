import assert from 'node:assert/strict'
import test from 'node:test'
import { parseAnalyticsRuntimeConfig } from './config'

test('accepts enabled and disabled runtime analytics configuration', () => {
  assert.equal(parseAnalyticsRuntimeConfig(null), null)
  assert.deepEqual(parseAnalyticsRuntimeConfig({
    environment: 'production',
    release: 'abc123',
  }), {
    environment: 'production',
    release: 'abc123',
  })
})

test('fails closed for malformed runtime analytics configuration', () => {
  assert.equal(parseAnalyticsRuntimeConfig({
    environment: 'staging',
    release: null,
  }), null)
  assert.equal(parseAnalyticsRuntimeConfig({
    environment: 'test',
    release: 123,
  }), null)
})
