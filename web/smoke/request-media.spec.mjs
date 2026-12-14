import assert from 'node:assert/strict'
import test from 'node:test'
import { verifyMedia } from './request-media.mjs'

test('a frame decoded before a failed follow-up range does not pass verification', async () => {
  const video = { kind: 'VideoPlayback', size_bytes: 8, media_type: 'video/mp4' }
  const followUp = Promise.withResolvers()
  const outage = new Error('HTTP 503')
  let handle, pending
  const request = range => handle({
    request: () => ({ headers: () => ({ range }) }),
    fulfill: async () => {},
    abort: async () => {},
  })
  const page = {
    route: (_, handler) => { handle = handler },
    setContent() {},
    locator: () => ({
      async evaluate() {
        await request('bytes=0-3')
        pending = request('bytes=4-')
      },
    }),
    async evaluate() {},
    async unrouteAll({ behavior }) {
      assert.equal(behavior, 'wait')
      followUp.reject(outage)
      await pending
    },
  }
  const read = async range => {
    if (range === 'bytes=4-7') return followUp.promise
    assert.equal(range, 'bytes=0-3')
    return new Response('abcd', {
      status: 206, headers: { 'content-range': 'bytes 0-3/8', 'content-type': 'video/mp4' },
    })
  }
  await assert.rejects(verifyMedia(page, '/video', video, read), error => error.cause === outage)
})
