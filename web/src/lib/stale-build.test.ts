import assert from 'node:assert/strict'
import { afterEach, test } from 'node:test'
import { TEMPORARY_FAILURE_HEADER, TemporaryFailureError } from '../api/temporary-failure'
import './page-state-test-fixtures'
import { fetchServerFunction } from './stale-build'

const originalFetch = globalThis.fetch
afterEach(() => {
  globalThis.fetch = originalFetch
})

function answering(answer: () => Promise<Response>) {
  const server = { done: 0 }
  globalThis.fetch = () => {
    server.done += 1
    return answer()
  }
  return server
}
const unanswered = [
  () => Promise.reject<Response>(new TypeError('Failed to fetch')),
  () => Promise.resolve(new Response('fetch failed', { status: 503, headers: { [TEMPORARY_FAILURE_HEADER]: '1' } })),
  () => Promise.resolve(new Response('<html>', { status: 502 })),
]

test('a read without an answer is sent once and fails as temporary', async () => {
  for (const answer of unanswered) {
    const server = answering(answer)
    await assert.rejects(fetchServerFunction('/_serverFn/read'), TemporaryFailureError)
    assert.equal(server.done, 1)
  }
})

test('a change whose answer is lost is sent once and never looks repeatable', async () => {
  for (const answer of unanswered) {
    const server = answering(answer)
    const outcome: unknown = await fetchServerFunction('/_serverFn/change', { method: 'POST' }).catch((error: unknown) => error)
    assert.equal(outcome instanceof TemporaryFailureError, false)
    assert.equal(server.done, 1)
  }
})

test('a refusal reaches the caller unchanged after one call', async () => {
  for (const status of [401, 403, 404, 409, 429, 500]) {
    const server = answering(() => Promise.resolve(new Response('no', { status })))
    assert.equal((await fetchServerFunction('/_serverFn/read')).status, status)
    assert.equal(server.done, 1)
  }
})
