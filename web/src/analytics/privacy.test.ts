import assert from 'node:assert/strict'
import test from 'node:test'
import type { CaptureResult } from './types'
import { sanitizeCapture } from './privacy'

const siteOrigin = 'https://scopevcs.com'

test('privacy boundary removes route parameters, query values, and unknown properties', () => {
  const capture: CaptureResult = {
    event: '$pageview',
    properties: {
      $current_url: 'https://scopevcs.com/adam/private-repo/code?path=secret.rs',
      $host: 'scopevcs.com',
      $geoip_disable: false,
      $pathname: '/adam/private-repo/code',
      $process_person_profile: true,
      $referrer: 'https://scopevcs.com/adam/private-repo',
      distinct_id: 'anonymous-id',
      owner: 'adam',
      path: 'secret.rs',
      repo: 'private-repo',
      request_id: 'req_secret',
      route_name: 'repository_code',
      token: 'phc_project',
      utm_source: 'docs',
    },
    uuid: 'event-id',
  }

  assert.deepEqual(sanitizeCapture(capture, siteOrigin), {
    event: '$pageview',
    properties: {
      $current_url: 'https://scopevcs.com/repository/code',
      $host: 'scopevcs.com',
      $geoip_disable: true,
      $pathname: '/repository/code',
      $process_person_profile: false,
      distinct_id: 'anonymous-id',
      route_name: 'repository_code',
      utm_source: 'docs',
    },
    uuid: 'event-id',
  })
})

test('privacy boundary rejects every browser event outside the contract', () => {
  for (const event of ['$autocapture', '$identify']) {
    const capture = {
      event,
      properties: { distinct_id: 'anonymous-id', route_name: 'home' },
      uuid: 'event-id',
    }
    assert.equal(sanitizeCapture(capture, siteOrigin), null, event)
  }
})

test('frontend errors retain only fixed classification, safe code locations, and deployment context', () => {
  const capture: CaptureResult = {
    event: 'diagnostics:frontend_error',
    properties: {
      distinct_id: 'scope_usr_123',
      environment: 'test',
      error_kind: 'type_error',
      error_origin: 'route',
      error_frames: 'index-AbC123.js:1:2345 vendor-9z.js:3:44',
      error_name: 'HttpError',
      error_operation: 'private-operation',
      exception_message: 'private repository failed at /adam/secret',
      exception_stack: 'private repository stack',
      url: 'https://scopevcs.com/private-repository',
      release: 'web-abc123',
      route_name: 'request_changes',
      source: 'browser',
      token: 'phc_project',
    },
    uuid: 'event-id',
    timestamp: '2026-10-08T18:00:00.000Z',
  }

  assert.deepEqual(sanitizeCapture(capture, siteOrigin), {
    event: 'diagnostics:frontend_error',
    properties: {
      $geoip_disable: true,
      $process_person_profile: false,
      distinct_id: 'scope_usr_123',
      environment: 'test',
      error_frames: 'index-AbC123.js:1:2345 vendor-9z.js:3:44',
      error_kind: 'type_error',
      error_name: 'HttpError',
      error_origin: 'route',
      release: 'web-abc123',
      route_name: 'request_changes',
      source: 'browser',
    },
    uuid: 'event-id',
    timestamp: '2026-10-08T18:00:00.000Z',
  })

  for (const [errorFrames, errorName] of [
    ['https://scopevcs.com/assets/index-AbC123.js:1:2', 'acme private-repo'],
    ['adam/secret.js:1:2', 'Error'],
    ['a.js:1:1 b.js:1:1 c.js:1:1 d.js:1:1 e.js:1:1 f.js:1:1', 'x'],
  ] as const) {
    const unsafe = sanitizeCapture({
      ...capture,
      properties: { ...capture.properties, error_frames: errorFrames, error_name: errorName },
    }, siteOrigin)
    assert.equal(unsafe?.properties.error_frames, undefined, errorFrames)
    assert.equal(unsafe?.properties.error_name, undefined, errorName)
  }
})

