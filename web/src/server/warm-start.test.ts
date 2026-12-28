import assert from 'node:assert/strict'
import { test } from 'node:test'

import { warmStart } from './warm-start'

test('opens every page signed out, even when some of them fail', async () => {
  const opened: Request[] = []
  await warmStart((request) => {
    opened.push(request)
    if (opened.length === 1) throw new Error('the page broke')
    return opened.length === 2
      ? Promise.reject(new Error('the API is missing'))
      : Promise.resolve(new Response('page'))
  })

  assert.equal(opened.length, 3)
  for (const { headers, method } of opened) {
    assert.equal(method, 'GET')
    assert.equal(headers.has('cookie') || headers.has('authorization'), false)
  }
})

test('ends and cancels a page that never answers', async () => {
  const cancelled: boolean[] = []
  await warmStart(({ signal }) => {
    signal.addEventListener('abort', () => cancelled.push(true), { once: true })
    return new Promise(() => {})
  }, 5)

  assert.deepEqual(cancelled, [true])
})
