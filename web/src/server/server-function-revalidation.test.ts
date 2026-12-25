import assert from 'node:assert/strict'
import test from 'node:test'
import { compressResponse } from './response-compression'
import { secureResponse } from './security-headers'
import { revalidateServerFunction } from './server-function-revalidation'

const url = 'https://scope.test/_serverFn/abc?payload=files'

function reply(value: unknown, init: ResponseInit = {}) {
  return new Response(JSON.stringify(value), { headers: { 'content-type': 'application/json' }, ...init })
}

function ask(response: Response, tag: string | null = null, target = url, method = 'GET') {
  return revalidateServerFunction(new Request(target, { method, headers: tag ? { 'if-none-match': tag } : {} }), response)
}

test('an unchanged reply is confirmed without its body, and never for a caller who may see something else', async () => {
  const first = await ask(reply({ files: ['secret'] }))
  const tag = first.headers.get('etag')
  assert.equal(first.headers.get('cache-control'), 'private, no-cache')
  assert.deepEqual(await first.json(), { files: ['secret'] })

  const repeat = await ask(reply({ files: ['secret'] }), tag)
  assert.equal(repeat.status, 304)
  assert.equal(await repeat.text(), '')
  assert.equal(repeat.headers.get('etag'), tag)

  const otherAccount = await ask(reply({ files: ['public'] }), tag)
  assert.equal(otherAccount.status, 200)
  assert.deepEqual(await otherAccount.json(), { files: ['public'] })
  for (const status of [401, 403, 404, 500]) {
    const denied = reply({ files: ['secret'] }, { status })
    assert.equal(await ask(denied, tag), denied)
  }
})

test('writes, streams, pages and explicitly uncacheable replies stay untagged', async () => {
  const tag = (await ask(reply({ ok: true }))).headers.get('etag')
  const cases: Array<[Response, string?, string?]> = [
    [reply({ ok: true }), url, 'POST'],
    [reply({ ok: true }), 'https://scope.test/lab/repo'],
    [reply({ ok: true }, { headers: { 'content-type': 'application/json', 'cache-control': 'no-store' } })],
    [reply({ ok: true }, { headers: { 'content-type': 'application/x-tss-framed' } })],
  ]
  for (const [response, target, method] of cases) assert.equal(await ask(response, tag, target, method), response)
})

test('a confirmed reply carries the cookies and security headers of the full reply', async () => {
  const send = async (tag: string | null) => {
    const headers = new Headers({ 'content-type': 'application/json' })
    headers.append('set-cookie', 'session=next; HttpOnly')
    headers.append('set-cookie', 'handshake=; Max-Age=0')
    const request = new Request(url, { headers: { 'accept-encoding': 'gzip', ...tag ? { 'if-none-match': tag } : {} } })
    return secureResponse(compressResponse(request, await revalidateServerFunction(request, reply('x'.repeat(4_000), { headers }))), {
      clerkOrigin: null, nonce: 'n', production: true,
    })
  }
  const full = await send(null)
  const confirmed = await send(full.headers.get('etag'))
  assert.equal(confirmed.status, 304)
  assert.equal(full.headers.get('content-encoding'), 'gzip')
  const kept = (response: Response) => [...response.headers]
    .filter(([name]) => !['content-encoding', 'content-type', 'vary'].includes(name))
  assert.equal(full.headers.getSetCookie().length, 2)
  assert.deepEqual(kept(confirmed), kept(full))
})
