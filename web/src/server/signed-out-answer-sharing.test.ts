import assert from 'node:assert/strict'
import test from 'node:test'
import { createSignedOutAnswerSharing } from './signed-out-answer-sharing'

const url = 'https://scope.test/_serverFn/abc?payload=files'
const visitor = {
  accept: 'application/json',
  'accept-encoding': 'gzip, br',
  cookie: '__client_uat=0; __client_uat_FBpQVQBl=0',
  'sec-ch-ua-platform': '"macOS"',
  'sec-fetch-site': 'same-origin',
  'user-agent': 'Mozilla',
}
const turn = () => new Promise((resolve) => setImmediate(resolve))

function ask(headers: Record<string, string> = {}, target = url, init: RequestInit = {}) {
  return new Request(target, { ...init, headers: { ...visitor, ...headers } })
}

function reply(body: BodyInit | null = 'files', headers: Record<string, string> = {}, status = 200) {
  return new Response(body, { status, headers: { 'content-type': 'application/json', 'x-clerk-auth-status': 'signed-out', ...headers } })
}

function server(options?: Parameters<typeof createSignedOutAnswerSharing>[0]) {
  const share = createSignedOutAnswerSharing(options)
  const work: Array<{ request: Request; finish: (response: Response) => void; fail: (error: Error) => void }> = []
  const send = (request: Request) => share(request, (asked) =>
    new Promise<Response>((finish, fail) => { work.push({ request: asked, finish, fail }) }))
  const nth = (index: number) => {
    const begun = work[index]
    assert.ok(begun)
    return begun
  }
  return { nth, send, work }
}

test('signed-out readers share only an answer begun after they asked, and it is dropped once handed out', async () => {
  const { nth, send, work } = server()
  const first = send(ask())
  const waiting = [
    send(ask({ 'x-real-ip': '203.0.113.1', 'user-agent': 'Chrome 1', 'accept-language': 'de', referer: 'https://scope.test/a' })),
    send(ask({ 'x-real-ip': '203.0.113.2', 'user-agent': 'Firefox', te: 'trailers', dnt: '1', cookie: '__client_uat=0', 'accept-encoding': 'br, gzip', 'sec-ch-ua-platform': '"Linux"' })),
  ]
  await turn()
  assert.equal(work.length, 1)
  nth(0).finish(reply('before'))
  assert.equal(await (await first).text(), 'before')
  await turn()
  assert.equal(work.length, 2)
  const late = send(ask())
  for (const name of ['cookie', 'x-real-ip', 'user-agent', 'accept-language', 'referer']) assert.equal(nth(1).request.headers.get(name), null, name)
  assert.equal(nth(1).request.headers.get('accept-encoding'), 'br')
  assert.equal(nth(1).request.headers.get('sec-ch-ua-platform'), 'posix')
  nth(1).finish(reply('after', { etag: 'W/"2"' }))
  for (const response of await Promise.all(waiting)) {
    assert.equal(await response.text(), 'after')
    assert.equal(response.headers.get('etag'), 'W/"2"')
  }
  await turn()
  assert.equal(work.length, 3)
  nth(2).finish(reply('later'))
  assert.equal(await (await late).text(), 'later')
  const next = send(ask())
  await turn()
  assert.equal(work.length, 4)
  nth(3).finish(reply('fresh'))
  assert.equal(await (await next).text(), 'fresh')
})

test('a call that may identify its reader, or asks something else, always gets its own answer', async () => {
  const { send, work } = server()
  void send(ask())
  const alone = [
    ask({ authorization: 'Bearer token' }),
    ask({ cookie: '__client_uat=0; __session=token' }),
    ask({ cookie: '__client_uat=0; __session_FBpQVQBl=token' }),
    ask({ cookie: '__client_uat=1798321469' }),
    ask({ cookie: '__client_uat=0; __clerk_db_jwt=browser' }),
    ask({ cookie: '__client_uat=0; something=new' }),
    ask({ 'x-something': 'new' }),
    ask({ 'sec-fetch-site': 'cross-site' }),
    ask({}, `${url}&__clerk_handshake=token`),
    ask({}, 'https://scope.test/lab/repo?payload=files'),
    ask({}, url, { method: 'POST' }),
  ]
  for (const request of alone) void send(request)
  assert.deepEqual(work.slice(1).map(({ request }) => request), alone)
  const different = [
    ask({}, `${url}2`),
    ask({ 'if-none-match': 'W/"1"' }),
    ask({ 'accept-encoding': 'gzip' }),
    ask({ 'sec-ch-ua-platform': '"Windows"' }),
  ]
  const before = work.length
  for (const request of different) void send(request)
  assert.equal(work.length, before + different.length)

  const { accept, 'accept-encoding': encoding, cookie } = visitor
  const macs = ['Safari on a Mac', 'Firefox on Linux'].map((agent) =>
    new Request(url, { headers: { accept, 'accept-encoding': encoding, cookie, 'sec-fetch-site': 'same-origin', 'user-agent': agent } }))
  const windows = new Request(url, { headers: { accept, 'accept-encoding': encoding, cookie, 'sec-fetch-site': 'same-origin', 'user-agent': 'Firefox on Windows' } })
  for (const request of [...macs, windows]) void send(request)
  assert.equal(work.length, before + different.length)
})

test('an answer that failed, is too large, or carries anything meant for one reader is given to nobody else', async () => {
  const refused: Array<Response | Error> = [
    new Error('down'),
    reply('no', {}, 404),
    reply('x'.repeat(101)),
    reply('mine', { 'set-cookie': 'a=1' }),
    reply('mine', { 'x-request-id': '1' }),
    reply('mine', { vary: 'Accept-Encoding, Cookie' }),
    reply('mine', { 'x-clerk-auth-status': 'signed-in' }),
    new Response('mine', { headers: { 'content-type': 'application/json' } }),
  ]
  for (const answer of refused) {
    const { nth, send, work } = server({ largestAnswerBytes: 100 })
    const first = send(ask())
    const waiting = [send(ask()), send(ask())]
    nth(0).finish(reply())
    await first
    await turn()
    if (answer instanceof Error) nth(1).fail(answer)
    else nth(1).finish(answer)
    await turn()
    await turn()
    assert.equal(work.length, 4)
    nth(2).finish(reply('own 1'))
    nth(3).finish(reply('own 2'))
    assert.deepEqual(await Promise.all((await Promise.all(waiting)).map((response) => response.text())), ['own 1', 'own 2'])
  }
})

test('a reader who leaves or a stuck answer holds nobody, and work nobody waits for stops', async () => {
  const { nth, send, work } = server({ longestWaitMs: 5 })
  const [gone, alsoGone] = [new AbortController(), new AbortController()] as const
  void send(ask())
  const left = send(ask({}, url, { signal: gone.signal }))
  const alsoLeft = send(ask({}, url, { signal: alsoGone.signal }))
  const stays = send(ask())
  while (work.length < 2) await turn()
  gone.abort()
  alsoGone.abort()
  assert.deepEqual([(await left).status, (await alsoLeft).status], [499, 499])
  assert.equal(nth(1).request.signal.aborted, false)
  nth(1).finish(reply('whole'))
  assert.equal(await (await stays).text(), 'whole')

  const last = new AbortController()
  void send(ask({}, url, { signal: last.signal }))
  while (work.length < 3) await turn()
  last.abort()
  assert.equal(nth(2).request.signal.aborted, true)
})

test('a first answer that hangs delays one group and nobody after it', async () => {
  const { nth, send, work } = server({ longestWaitMs: 5 })
  const hanging = send(ask())
  const waited = send(ask())
  while (work.length < 2) await turn()
  nth(1).finish(reply('own'))
  assert.equal(await (await waited).text(), 'own')
  const later = send(ask())
  assert.equal(work.length, 3)
  nth(0).finish(reply('late'))
  await hanging
  const together = [send(ask()), send(ask())]
  assert.equal(work.length, 3)
  nth(2).finish(reply('later'))
  await later
  await turn()
  assert.equal(work.length, 4)
  nth(3).finish(reply('together'))
  assert.deepEqual(await Promise.all((await Promise.all(together)).map((response) => response.text())), ['together', 'together'])
})

test('a group whose only reader left is replaced by the next readers', async () => {
  const { nth, send, work } = server()
  const first = send(ask())
  const opener = new AbortController()
  const left = send(ask({}, url, { signal: opener.signal }))
  opener.abort()
  assert.equal((await left).status, 499)
  const together = [send(ask()), send(ask())]
  nth(0).finish(reply())
  await first
  await turn()
  assert.equal(work.length, 2)
  nth(1).finish(reply('together'))
  assert.deepEqual(await Promise.all((await Promise.all(together)).map((response) => response.text())), ['together', 'together'])
})
