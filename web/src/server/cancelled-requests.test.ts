import assert from 'node:assert/strict'
import { test } from 'node:test'

import { ignoreCancelledRequests } from './cancelled-requests'

const clientReset = Object.assign(new Error('aborted'), { code: 'ECONNRESET' })

test('answers a request the client cancelled instead of raising its abort error', async () => {
  const controller = new AbortController()
  const fetch = ignoreCancelledRequests(async (request: Request) => {
    controller.abort(clientReset)
    throw request.signal.reason
  })

  const response = await fetch(new Request('http://scope.test/_serverFn/x', { signal: controller.signal }))

  assert.equal(response.status, 499)
})

test('still raises failures of requests the client is waiting for', async () => {
  const failure = new Error('loader failed')
  const fetch = ignoreCancelledRequests(async () => {
    throw failure
  })

  await assert.rejects(fetch(new Request('http://scope.test/_serverFn/x')), failure)
})
