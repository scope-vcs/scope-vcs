import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { generateKeyPairSync, sign } from 'node:crypto'
import { once } from 'node:events'
import { createServer } from 'node:http'
import { setTimeout as delay } from 'node:timers/promises'
import { after, before, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { builtServerFunctions } from './server-functions-smoke.mjs'

const clerkHost = 'clerk.scope.example'
const { privateKey, publicKey } = generateKeyPairSync('rsa', { modulusLength: 2048 })
const mints = []
let authorization
let mintResponse = async () => ({ status: 200 })
let origin
let web
let output = ''

const upstream = createServer(async (request, response) => {
  const session = /^\/v1\/sessions\/([^/]+)\/tokens\/scope_api$/.exec(request.url)?.[1]
  let body = { identity: null, user: null }
  if (session) {
    mints.push(session)
    upstream.emit('mint', session)
    const { status } = await mintResponse()
    response.statusCode = status
    body = status === 200 ? { jwt: jwt({ sub: session }) } : { errors: [] }
  } else {
    authorization = request.headers.authorization
  }
  response.setHeader('content-type', 'application/json')
  response.end(JSON.stringify(body))
  if (session) upstream.emit('minted', session)
})

before(async () => {
  const upstreamUrl = await listen(upstream)
  const reserved = createServer()
  origin = await listen(reserved)
  await new Promise((resolve) => reserved.close(resolve))
  web = spawn(process.execPath, [fileURLToPath(new URL('../.output/server/index.mjs', import.meta.url))], {
    env: {
      ...process.env,
      NODE_ENV: 'production',
      HOST: '127.0.0.1',
      PORT: new URL(origin).port,
      CLERK_API_URL: upstreamUrl,
      CLERK_JWT_KEY: publicKey.export({ format: 'pem', type: 'spki' }),
      CLERK_SECRET_KEY: 'sk_live_scope_smoke',
      VITE_CLERK_PUBLISHABLE_KEY: `pk_live_${Buffer.from(`${clerkHost}$`).toString('base64')}`,
      SCOPE_CLERK_API_TOKEN_TEMPLATE: 'scope_api',
      SCOPE_API_INTERNAL_URL: upstreamUrl,
      SCOPE_API_PUBLIC_URL: upstreamUrl,
      SCOPE_CLI_INSTALL_URL: 'https://scope.example/install.sh',
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  for (const stream of [web.stdout, web.stderr]) {
    stream.on('data', (chunk) => { output = (output + chunk).slice(-8_000) })
  }
  const deadline = Date.now() + 30_000
  while (!await fetch(`${origin}/readyz`).then((response) => response.status < 500, () => false)) {
    assert.ok(web.exitCode === null && Date.now() < deadline, `built web server did not start: ${output}`)
    await delay(50)
  }
})

after(async () => {
  if (web?.exitCode === null) {
    web.kill('SIGKILL')
    await once(web, 'exit')
  }
  upstream.closeAllConnections()
  upstream.close()
})

test('a page load starts one mint without waiting, and the first data call joins it', { timeout: 30_000 }, async () => {
  await openPage()
  const release = Promise.withResolvers()
  mintResponse = () => release.promise
  const minting = once(upstream, 'mint', { signal: AbortSignal.timeout(5_000) })
  await openPage('sess_slow')
  await minting

  const data = loadAccount('sess_slow')
  release.resolve({ status: 200 })
  assert.equal((await data).status, 200)
  assert.deepEqual(mints.splice(0), ['sess_slow'], 'signed-out pages never mint and signed-in pages mint once')
  assert.equal(authorization, `Bearer ${jwt({ sub: 'sess_slow' })}`)
})

test('a failed page-load mint is swallowed and the next data call mints again', { timeout: 30_000 }, async () => {
  mintResponse = async () => ({ status: 500 })
  const minted = once(upstream, 'minted', { signal: AbortSignal.timeout(5_000) })
  await openPage('sess_failed')
  await minted
  await openPage()

  mintResponse = async () => ({ status: 200 })
  assert.equal((await loadAccount('sess_failed')).status, 200)
  assert.deepEqual(mints.splice(0), ['sess_failed', 'sess_failed'])
  assert.equal(web.exitCode, null, output)
})

async function openPage(session) {
  const response = await get('/scope/demo', session, { accept: 'text/html', 'sec-fetch-dest': 'document' })
  assert.equal(response.status, 200, output)
  assert.match(response.body, /<html/)
}

function loadAccount(session) {
  const [id] = [...builtServerFunctions()].find(([, name]) => name === 'loadAccountSession_createServerFn_handler')
  return get(`/_serverFn/${id}`, session, { 'sec-fetch-site': 'same-origin', 'x-tsr-serverfn': 'true' })
}

async function get(path, session, headers) {
  const now = Math.floor(Date.now() / 1000)
  const cookie = session
    ? `__client_uat=${now - 60}; __session=${jwt({
        azp: origin, exp: now + 60, iat: now - 5, iss: `https://${clerkHost}`, nbf: now - 5, sid: session, sub: 'user_smoke',
      })}`
    : ''
  const response = await fetch(origin + path, {
    headers: { ...headers, cookie },
    redirect: 'manual',
    signal: AbortSignal.timeout(10_000),
  })
  return { body: await response.text(), status: response.status }
}

function jwt(claims) {
  const content = [{ alg: 'RS256', kid: 'smoke', typ: 'JWT' }, { exp: 4_102_444_800, ...claims }]
    .map((part) => Buffer.from(JSON.stringify(part)).toString('base64url')).join('.')
  return `${content}.${sign('sha256', Buffer.from(content), privateKey).toString('base64url')}`
}

async function listen(server) {
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  return `http://127.0.0.1:${server.address().port}`
}
