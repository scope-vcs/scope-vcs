import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { generateKeyPairSync, sign } from 'node:crypto'
import { once } from 'node:events'
import { createServer } from 'node:http'
import { setTimeout as delay } from 'node:timers/promises'
import { after, before, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const clerkHost = 'clerk.scope.example'
const hundredfoldClock = 'const now = Date.now, start = now(); Date.now = () => start + (now() - start) * 100'
const signers = { current: generateKeyPairSync('rsa', { modulusLength: 2048 }), removed: generateKeyPairSync('rsa', { modulusLength: 2048 }) }
let published = ['current', 'removed']
let clerkAnswers = true
let keyRequests = 0
let origin
let web
let output = ''

const upstream = createServer((request, response) => {
  let body = { identity: null, user: null }
  if (request.url === '/v1/jwks') {
    keyRequests += 1
    if (!clerkAnswers) return
    body = { keys: published.map((kid) => ({ ...signers[kid].publicKey.export({ format: 'jwk' }), alg: 'RS256', kid, use: 'sig' })) }
  }
  response.setHeader('content-type', 'application/json')
  response.end(JSON.stringify(body))
})

before(async () => {
  const upstreamUrl = await listen(upstream)
  const reserved = createServer()
  origin = await listen(reserved)
  await new Promise((resolve) => reserved.close(resolve))
  const { CI: _, CLERK_JWT_KEY: __, TEST: ___, ...inherited } = process.env
  web = spawn(process.execPath, [
    '--import', `data:text/javascript,${encodeURIComponent(hundredfoldClock)}`,
    fileURLToPath(new URL('../.output/server/index.mjs', import.meta.url)),
  ], {
    env: {
      ...inherited,
      NODE_ENV: 'production',
      HOST: '127.0.0.1',
      PORT: new URL(origin).port,
      CLERK_API_URL: upstreamUrl,
      CLERK_SECRET_KEY: 'sk_live_scope_smoke',
      VITE_CLERK_PUBLISHABLE_KEY: `pk_live_${Buffer.from(`${clerkHost}$`).toString('base64')}`,
      SCOPE_API_INTERNAL_URL: upstreamUrl,
      SCOPE_API_PUBLIC_URL: upstreamUrl,
      SCOPE_CLI_INSTALL_URL: 'https://scope.example/install.sh',
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  for (const stream of [web.stdout, web.stderr]) {
    stream.on('data', (chunk) => { output = (output + chunk).slice(-8_000) })
  }
  await eventually(() => fetch(`${origin}/readyz`).then((response) => response.status < 500, () => false), 'start the web server')
})

after(async () => {
  if (web?.exitCode === null) {
    web.kill('SIGKILL')
    await once(web, 'exit')
  }
  upstream.closeAllConnections()
  upstream.close()
})

test('a quiet server renews Clerk’s keys before the next visitor and drops a removed key', { timeout: 60_000 }, async () => {
  assert.equal(await signedIn('removed'), true)
  await delay(500)

  published = ['current']
  await nextRefresh()
  clerkAnswers = false
  assert.equal(await signedIn('current'), true, 'the visitor needs nothing from Clerk')
  clerkAnswers = true
  assert.equal(await signedIn('removed'), false)
})

test('a refresh that Clerk never answers does not hold up a restart', { timeout: 60_000 }, async () => {
  clerkAnswers = false
  await nextRefresh()
  web.kill('SIGTERM')
  await once(web, 'exit', { signal: AbortSignal.timeout(4_000) })
})

async function nextRefresh() {
  const seen = keyRequests
  await eventually(() => keyRequests > seen, 'renew the keys without a visitor')
  await delay(100)
}

async function eventually(check, goal) {
  const deadline = Date.now() + 20_000
  while (!await check()) {
    assert.ok(web.exitCode === null && Date.now() < deadline, `the web server did not ${goal}: ${output}`)
    await delay(50)
  }
}

async function signedIn(kid) {
  const now = Math.floor(Date.now() / 1000)
  const token = jwt({ alg: 'RS256', kid, typ: 'JWT' }, {
    azp: origin, exp: now + 86_400, iat: now - 5, iss: `https://${clerkHost}`, nbf: now - 5, sid: 'sess_smoke', sub: 'user_smoke',
  })
  const response = await fetch(`${origin}/scope/demo`, {
    headers: { accept: 'text/html', cookie: `__client_uat=${now - 60}; __session=${token}`, 'sec-fetch-dest': 'document' },
    redirect: 'manual',
    signal: AbortSignal.timeout(5_000),
  })
  return (await response.text()).includes('user_smoke')
}

function jwt(header, claims) {
  const content = [header, claims].map((part) => Buffer.from(JSON.stringify(part)).toString('base64url')).join('.')
  return `${content}.${sign('sha256', Buffer.from(content), signers[header.kid].privateKey).toString('base64url')}`
}

async function listen(server) {
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  return `http://127.0.0.1:${server.address().port}`
}
