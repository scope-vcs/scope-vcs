import assert from 'node:assert/strict'
import { test } from 'node:test'
import { presentationRunnerResponse } from './presentation-runner'
import { contentSecurityPolicy } from './security-headers'

const html = '<script>run()</script>'
const runner = 'https://runner.test'
const parent = 'https://scope.test'

function serve(url: string, method = 'GET', app = parent) {
  return presentationRunnerResponse(new Request(url, { method }), html, runner, app)
}

test('the app can frame the separate runner without allowing inline app scripts', async () => {
  const policy = contentSecurityPolicy({ presentationOrigin: runner, production: true, nonce: 'test', clerkOrigin: null })
  assert.ok(policy.includes(`frame-src 'self' ${runner};`))
  assert.doesNotMatch(policy, /script-src [^;]*'unsafe-inline'/)
  assert.equal(serve(parent + '/index.html'), null)
  assert.equal(serve(runner + '.other.test/index.html'), null)
  const response = serve('http://runner.test/index.html')
  assert.ok(response)
  assert.equal(await response.text(), html)
  const csp = response.headers.get('content-security-policy') ?? ''
  assert.ok(csp.includes(`sandbox allow-scripts; frame-ancestors ${parent}; default-src 'none'`))
  assert.doesNotMatch(csp, /allow-same-origin/)
  assert.match(csp, /; script-src 'sha256-[^']+' blob:;/)
  assert.equal(response.headers.get('set-cookie'), null)
  assert.equal(response.headers.get('referrer-policy'), 'no-referrer')
  assert.equal(serve(runner + '/index.html', 'HEAD')?.body, null)
})

test('the runner host never falls through to app routes or accepts a missing or unsafe parent', () => {
  for (const path of ['/', '/sign-in', '/install.sh', '/api', '/assets/file.js']) {
    assert.equal(serve(runner + path)?.status, 404)
  }
  for (const app of ['', runner, 'http://scope.test', 'https://scope.test/path']) {
    assert.equal(serve(runner + '/index.html', 'GET', app)?.status, 404)
  }
  assert.equal(serve(runner + '/index.html', 'POST')?.status, 405)
})
