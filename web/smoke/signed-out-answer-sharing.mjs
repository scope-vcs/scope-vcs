import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { createServer, get } from 'node:http'
import { setTimeout as delay } from 'node:timers/promises'
import { after, before, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { builtServerFunctions } from './server-functions-smoke.mjs'

const functions = new Map([...builtServerFunctions()].map(([id, handler]) => [handler, id]))
let apiCalls = 0
let apiStatus = 500
let origin
let web
let output = ''

const api = createServer(async (_request, response) => {
  apiCalls += 1
  if (apiCalls === 1) await delay(200)
  response.writeHead(apiStatus, { 'content-type': 'application/json' })
  response.end(JSON.stringify({ code: apiStatus === 404 ? 'not_found' : 'internal', message: 'No.', retryable: apiStatus !== 404 }))
})

before(async () => {
  const apiUrl = await listen(api)
  const reserved = createServer()
  origin = await listen(reserved)
  await new Promise((resolve) => reserved.close(resolve))
  const { CI: _, TEST: __, ...inherited } = process.env
  web = spawn(process.execPath, [fileURLToPath(new URL('../.output/server/index.mjs', import.meta.url))], {
    env: {
      ...inherited,
      NODE_ENV: 'production',
      HOST: '127.0.0.1',
      PORT: new URL(origin).port,
      CLERK_SECRET_KEY: 'sk_live_scope_smoke',
      VITE_CLERK_PUBLISHABLE_KEY: `pk_live_${Buffer.from('clerk.scope.example$').toString('base64')}`,
      SCOPE_API_INTERNAL_URL: apiUrl,
      SCOPE_API_PUBLIC_URL: apiUrl,
      SCOPE_CLI_INSTALL_URL: 'https://scope.example/install.sh',
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  for (const stream of [web.stdout, web.stderr]) {
    stream.on('data', (chunk) => { output = (output + chunk).slice(-8_000) })
  }
  const deadline = Date.now() + 30_000
  while (!await fetch(`${origin}/readyz`).then(() => true, () => false)) {
    assert.ok(Date.now() < deadline, `The web server did not start.\n${output}`)
    await delay(50)
  }
})

after(async () => {
  if (web?.exitCode === null) {
    web.kill('SIGKILL')
    await once(web, 'exit')
  }
  api.closeAllConnections()
  api.close()
})

test('signed-out readers share an answer from the API but never its failure', { timeout: 60_000 }, async () => {
  for (const [handler, status, calls] of [
    ['loadRepoHome', 404, 2],
    ['loadRepoHome', 500, 6],
    ['loadRepoLiveState', 500, 6],
  ]) {
    apiCalls = 0
    apiStatus = status
    const first = visit(handler)
    while (apiCalls === 0) await delay(5)
    const answers = await Promise.all([first, ...Array.from({ length: 4 }, () => visit(handler))])
    assert.equal(apiCalls, calls, `${handler} with ${status}: ${JSON.stringify(answers[1])}\n${output}`)
  }
  const refused = await visit('loadRepoHome', {})
  assert.equal(refused.headers['x-scope-failed-answer'], '1', 'an error that never reached the API is marked too')
})

function visit(handler, data = { owner: 'lab', repo: 'demo' }) {
  const id = functions.get(`${handler}_createServerFn_handler`)
  assert.ok(id, handler)
  const payload = JSON.stringify(serialized({ data }))
  return new Promise((resolve, reject) => {
    get(`${origin}/_serverFn/${id}?payload=${encodeURIComponent(payload)}`, {
      headers: { accept: 'application/json', 'sec-fetch-site': 'same-origin', 'x-tsr-serverfn': 'true' },
    }, async (response) => {
      let body = ''
      for await (const chunk of response) body += chunk
      resolve({ body, headers: response.headers, status: response.statusCode })
    }).on('error', reject)
  })
}

function serialized(value) {
  let objects = 0
  const node = (part) => typeof part === 'string'
    ? { t: 1, s: part }
    : { t: 10, i: objects++, p: { k: Object.keys(part), v: Object.values(part).map(node) }, o: 0 }
  return { t: node(value), f: 127, m: [] }
}

async function listen(server) {
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  return `http://127.0.0.1:${server.address().port}`
}
