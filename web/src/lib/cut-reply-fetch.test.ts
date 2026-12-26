import assert from 'node:assert/strict'
import test from 'node:test'
import { withCutRepliesReplaced } from './cut-reply-fetch'

const whole = '{"files":["a","b"]}'

function browser(...replies: Array<{ body: string; tag?: string }>) {
  const asked: Array<RequestCache | undefined> = []
  const send: typeof fetch = (_input, init) => {
    asked.push(init?.cache)
    const { body, tag } = replies.shift() ?? { body: whole, tag: 'W/"whole"' }
    return Promise.resolve(new Response(body, { headers: { 'content-type': 'application/json', ...tag ? { etag: tag } : {} } }))
  }
  return { asked, read: () => withCutRepliesReplaced(send)('/_serverFn/a') }
}

test('a stored reply that was cut short is replaced past the browser cache, where its tag would keep confirming it', async () => {
  for (const body of ['', '{"files":[', '{"files":["a']) {
    const { asked, read } = browser({ body, tag: 'W/"whole"' })
    const reply = await read()
    assert.deepEqual(await reply.json(), JSON.parse(whole))
    assert.equal(reply.headers.get('etag'), 'W/"whole"')
    assert.deepEqual(asked, [undefined, 'reload'])
  }
})

test('a whole reply is read once, and one that stays cut is reported instead of asked for again', async () => {
  const healthy = browser({ body: whole, tag: 'W/"whole"' })
  assert.deepEqual(await (await healthy.read()).json(), JSON.parse(whole))
  assert.deepEqual(healthy.asked, [undefined])
  const broken = browser({ body: '{', tag: 'W/"whole"' }, { body: '{', tag: 'W/"whole"' })
  await assert.rejects((await broken.read()).json(), SyntaxError)
  assert.equal(broken.asked.length, 2)
})
