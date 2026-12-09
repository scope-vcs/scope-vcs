import assert from 'node:assert/strict'
import test from 'node:test'
import { routeHasPending, routeNeedsRetry, viewerSessionRefresh } from './viewer-session-refresh'

const loaded = [{ status: 'success' }]
const failed = [{ status: 'success' }, { status: 'error' }]
const decide = (input: Partial<Parameters<typeof viewerSessionRefresh>[0]>) => viewerSessionRefresh({
  matches: loaded,
  previous: undefined,
  renderedViewerId: 'maya',
  userId: 'maya',
  ...input,
})

test('a signed-in cold open already rendered for that viewer is not loaded twice', () => {
  assert.equal(decide({}), false)
  assert.equal(decide({ previous: 'maya' }), false)
})

test('a cold open refreshes when the rendered viewer differs or is unknown', () => {
  assert.equal(decide({ renderedViewerId: null }), true)
  assert.equal(decide({ renderedViewerId: undefined }), true)
  assert.equal(decide({ renderedViewerId: 'ravi' }), true)
  assert.equal(decide({ renderedViewerId: null, userId: null }), false, 'a signed-out cold open needs no refresh')
})

test('a cold open retries failed matches and detects pending or error states for Clerk follow-up', () => {
  assert.equal(decide({ matches: failed }), true)
  assert.equal(decide({ matches: [{ status: 'notFound' }] }), true)
  assert.equal(decide({ previous: 'maya', matches: failed }), false)
  assert.equal(routeNeedsRetry(failed), true)
  assert.equal(routeNeedsRetry([{ status: 'notFound' }]), true)
  assert.equal(routeHasPending([{ status: 'pending' }]), true)
  assert.equal(routeHasPending(loaded), false)
})

test('every sign-in, sign-out, and account switch refreshes', () => {
  assert.equal(decide({ previous: null, userId: 'maya' }), true)
  assert.equal(decide({ previous: 'maya', userId: null }), true)
  assert.equal(decide({ previous: 'maya', userId: 'ravi', renderedViewerId: 'ravi' }), true)
  assert.equal(decide({ previous: null, userId: null, matches: failed }), false)
})
