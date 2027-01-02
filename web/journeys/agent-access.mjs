import assert from 'node:assert/strict'
import { createHash, randomBytes } from 'node:crypto'
import { once } from 'node:events'
import { createServer } from 'node:http'
import { test } from 'node:test'
import { clerk, clerkSetup } from '@clerk/testing/playwright'
import { chromium } from 'playwright'
import { assertRailwayPreview } from '../../bench/target-safety.mjs'
import { clerkDevelopmentInstance } from '../../deploy/scripts/preview-environment-plan.mjs'
import { baseUrl } from '../smoke/browser-smoke.mjs'
import { collaborators, signIn } from './actors.mjs'

const api = process.env.SCOPE_API_URL.replace(/\/$/, '')
const { issuer, secretKey } = clerkDevelopmentInstance({
  publishableKey: process.env.VITE_CLERK_PUBLISHABLE_KEY,
  secretKey: process.env.CLERK_SECRET_KEY,
})
const appName = `Scope Journey ${crypto.randomUUID().slice(0, 8)}`
const { email } = collaborators.contributor

async function createAgent(t, callback) {
  const endpoint = 'https://api.clerk.com/v1/oauth_applications'
  const headers = { authorization: `Bearer ${secretKey}`, 'content-type': 'application/json' }
  const response = await fetch(endpoint, {
    method: 'POST', headers, redirect: 'error', signal: AbortSignal.timeout(15_000),
    body: JSON.stringify({ name: appName, redirect_uris: [callback], public: true, scopes: 'read offline_access' }),
  })
  assert.ok(response.ok, `Clerk refused the test application (HTTP ${response.status})`)
  const app = await response.json()
  t.after(async () => {
    const removed = await fetch(`${endpoint}/${app.id}`, {
      method: 'DELETE', headers, redirect: 'error', signal: AbortSignal.timeout(15_000),
    })
    assert.ok(removed.ok, `Could not remove ${appName} from Clerk (HTTP ${removed.status})`)
  })
  return app.client_id
}

async function exchange(clientId, resource, grant) {
  const response = await fetch(`${issuer}/oauth/token`, {
    method: 'POST', redirect: 'error', signal: AbortSignal.timeout(15_000),
    body: new URLSearchParams({ client_id: clientId, resource, ...grant }),
  })
  assert.ok(response.ok, `Clerk refused ${grant.grant_type} (HTTP ${response.status})`)
  const result = await response.json()
  assert.ok(result.access_token)
  return result
}

async function connect(t, page, resource) {
  await using listener = createServer((_, response) => response.end('Authorized'))
  listener.listen(0, '127.0.0.1')
  await once(listener, 'listening')
  const callback = `http://127.0.0.1:${listener.address().port}/callback`
  const clientId = await createAgent(t, callback)
  const verifier = randomBytes(32).toString('base64url')
  const state = crypto.randomUUID()
  const query = new URLSearchParams({
    client_id: clientId, response_type: 'code', scope: 'read offline_access', resource,
    state, redirect_uri: callback, code_challenge_method: 'S256',
    code_challenge: createHash('sha256').update(verifier).digest('base64url'),
  })
  await page.goto(`${issuer}/oauth/authorize?${query}`)
  await page.getByRole('textbox', { name: 'Email address' }).waitFor()
  assert.equal(new URL(page.url()).origin, issuer.replace('.clerk.accounts.dev', '.accounts.dev'))
  await clerk.signIn({ page, emailAddress: email })
  await page.getByRole('heading', { name: appName }).waitFor()
  const [[request]] = await Promise.all([
    once(listener, 'request', { signal: AbortSignal.timeout(20_000) }),
    page.getByRole('button', { name: 'Allow', exact: true }).click(),
  ])
  const params = new URL(request.url, callback).searchParams
  assert.ok(params.get('state') === state && params.has('code'), 'Expected the consent callback for this agent')
  const first = await exchange(clientId, resource, {
    grant_type: 'authorization_code', code: params.get('code'), code_verifier: verifier, redirect_uri: callback,
  })
  return { first, clientId }
}

async function checkAccess(token, expected) {
  const response = await fetch(`${api}/mcp`, {
    method: 'POST', redirect: 'error', signal: AbortSignal.timeout(20_000),
    headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'repo_list', arguments: {} } }),
  })
  assert.equal(response.status, expected)
  const body = await response.json()
  if (expected === 200) assert.ok(body.result && !body.result.isError)
  else assert.match(body.message, /revoked this agent/)
}

test('revocation blocks an agent even after renewal until explicitly allowed', async t => {
  for (const url of [api, baseUrl]) {
    if (!/^http:\/\/localhost:\d+$/.test(url)) assertRailwayPreview(url, 'preview')
  }
  const metadata = await fetch(`${api}/.well-known/oauth-protected-resource/mcp`, { redirect: 'error' })
  const { resource, authorization_servers } = await metadata.json()
  assert.deepEqual(authorization_servers, [issuer])
  await clerkSetup({ dotenv: false })
  await using browser = await chromium.launch()
  const { page, context } = await signIn(browser, { email })
  const { first, clientId } = await connect(t, await context.newPage(), resource)
  await checkAccess(first.access_token, 200)

  const agents = page.getByRole('region', { name: 'Connected agents' })
  const rows = agents.getByRole('listitem')
  const row = rows.filter({ hasText: appName })
  const revoke = row.getByRole('button', { name: /^Revoke / })
  const allow = row.getByRole('button', { name: /^Allow / })
  const loaded = rows.or(agents.getByText('No connected agents.')).first()
  const deadline = performance.now() + 20_000
  do {
    const remaining = deadline - performance.now()
    assert.ok(remaining > 0, `Timed out waiting for ${appName} in Connected agents`)
    await page.goto(`${baseUrl}/settings`, { timeout: remaining })
    await loaded.waitFor({ timeout: Math.max(1, deadline - performance.now()) })
  } while (!await revoke.isVisible())
  await revoke.click()
  await page.getByRole('button', { name: 'Revoke agent', exact: true }).click()
  await allow.waitFor()
  await checkAccess(first.access_token, 403)
  assert.ok(first.refresh_token)
  const next = await exchange(clientId, resource, { grant_type: 'refresh_token', refresh_token: first.refresh_token })
  assert.ok(next.access_token !== first.access_token)
  await checkAccess(next.access_token, 403)
  await allow.click()
  await revoke.waitFor()
  await checkAccess(next.access_token, 200)
})
