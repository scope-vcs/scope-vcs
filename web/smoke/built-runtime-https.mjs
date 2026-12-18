import assert from 'node:assert/strict'
import { spawn, execFileSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { createServer as createHttpServer, request as httpRequest } from 'node:http'
import { createServer as createHttpsServer } from 'node:https'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { chromium, request as playwrightRequest } from 'playwright'

const webRoot = new URL('..', import.meta.url)
const builtServer = new URL('../.output/server/index.mjs', import.meta.url)

async function freePort() {
  const server = createHttpServer()
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve))
  const port = server.address().port
  await new Promise((resolve) => server.close(resolve))
  return port
}

async function ready(port, child) {
  const deadline = Date.now() + 30_000
  while (Date.now() < deadline && child.exitCode === null) {
    try {
      const response = await fetch(`http://127.0.0.1:${port}/readyz`, { signal: AbortSignal.timeout(2_000) })
      await response.body?.cancel()
      if (response.status < 500) return
    } catch {}
    await delay(100)
  }
  throw new Error(`built web server did not start (exit ${child.exitCode ?? 'pending'})`)
}

async function close(server) {
  server.closeAllConnections()
  await new Promise((resolve) => server.close(resolve))
}

async function checkPresentationRunner(page, api, origin) {
  assert.equal(await page.locator('html').getAttribute('data-presentation-origin'), origin)
  assert.equal((await api.get(origin + '/sign-in')).status(), 404)
  await page.goto(new URL('/dev/update-demo/requests/req_demo_ready?preview=presentation', page.url()).href)
  await page.waitForFunction(() => Boolean(globalThis.__TSR_ROUTER__?.state.resolvedLocation))
  const runnerUrl = origin + '/index.html'
  const preload = page.waitForEvent('framenavigated', frame => frame.url() === runnerUrl)
  const file = (name, html) => ({ name, mimeType: 'text/html', buffer: Buffer.from(html) })
  await page.getByLabel('Local preview').setInputFiles([
    file('index.html', '<main><scope-demo name="sample"/><scope-title/></main>'),
    file('sample.html', '<button>Replay</button><script>document.querySelector("button").onclick = e => e.target.textContent = self.origin + ":" + innerWidth</script>'),
  ])
  const run = page.getByRole('button', { name: 'Run demo' })
  await run.waitFor()
  const runner = await preload
  await runner.waitForLoadState()
  assert.equal(await runner.getByRole('button', { includeHidden: true }).count(), 0)
  const player = page.locator('iframe[title="sample demo"]')
  const replay = player.contentFrame().getByRole('button')
  await run.click()
  await replay.click({ timeout: 5000 })
  await page.getByRole('button', { name: 'More options' }).click()
  await page.getByRole('button', { name: 'Stop demo' }).click()
  await run.waitFor()
  const held = Promise.withResolvers()
  await page.route(runnerUrl, route => held.resolve(route), { times: 1 })
  const title = page.getByRole('heading', { name: 'Add bounded retry timing' })
  const before = await title.boundingBox()
  await run.click()
  const route = await held.promise
  assert.equal((await title.boundingBox()).y, before.y, 'the request stays in place while the runner loads')
  await route.continue()
  for (const width of [390, 1280]) {
    await page.setViewportSize({ width, height: 800 })
    await replay.click({ timeout: 5000 })
    assert.equal(await replay.textContent(), `null:${(await player.boundingBox()).width}`)
  }
}

test('compiled web server accepts same-origin HTTPS and rejects hostile origins behind TLS termination', { timeout: 90_000 }, async () => {
  const temporary = mkdtempSync(join(tmpdir(), 'scope-https-smoke-'))
  let child
  let proxy
  let browser
  let api
  let output = ''
  try {
    const key = join(temporary, 'key.pem')
    const certificate = join(temporary, 'certificate.pem')
    execFileSync('openssl', [
      'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
      '-keyout', key, '-out', certificate, '-subj', '/CN=localhost',
      '-addext', 'subjectAltName=DNS:localhost,IP:127.0.0.1',
    ], { stdio: 'ignore' })
    const upstreamPort = await freePort()
    const port = await freePort()
    const baseUrl = `https://127.0.0.1:${port}`
    const runner = `https://localhost:${port}`
    child = spawn(process.execPath, [fileURLToPath(builtServer)], {
      cwd: fileURLToPath(webRoot),
      env: {
        ...process.env,
        NODE_ENV: 'production',
        HOST: '127.0.0.1',
        PORT: String(upstreamPort),
        RAILWAY_ENVIRONMENT_ID: 'scope-https-smoke',
        VITE_SCOPE_PRESENTATION_ORIGIN: runner,
        SCOPE_PRESENTATION_PARENT_ORIGIN: baseUrl,
        CLERK_SECRET_KEY: process.env.CLERK_SECRET_KEY ?? 'sk_test_scope_e2e',
        SCOPE_API_INTERNAL_URL: process.env.SCOPE_API_INTERNAL_URL ?? 'http://127.0.0.1:8080',
        SCOPE_API_PUBLIC_URL: process.env.SCOPE_API_PUBLIC_URL ?? 'http://127.0.0.1:8080',
        SCOPE_CLI_INSTALL_URL: process.env.SCOPE_CLI_INSTALL_URL ?? 'https://scope.example/install.sh',
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    })
    for (const stream of [child.stdout, child.stderr]) {
      stream.on('data', (chunk) => { output = (output + chunk).slice(-8_000) })
    }
    await ready(upstreamPort, child)

    proxy = createHttpsServer({ key: readFileSync(key), cert: readFileSync(certificate) }, (incoming, outgoing) => {
      const upstream = httpRequest({
        hostname: '127.0.0.1',
        port: upstreamPort,
        path: incoming.url,
        method: incoming.method,
        headers: {
          ...incoming.headers,
          'x-forwarded-proto': 'https',
          'x-forwarded-host': incoming.headers.host,
        },
      }, (response) => {
        outgoing.writeHead(response.statusCode, response.headers)
        response.pipe(outgoing)
      })
      upstream.on('error', (error) => {
        outgoing.writeHead(502)
        outgoing.end(error.message)
      })
      incoming.pipe(upstream)
    })
    await new Promise((resolve) => proxy.listen(port, '127.0.0.1', resolve))
    api = await playwrightRequest.newContext({ ignoreHTTPSErrors: true, timeout: 5_000 })
    browser = await chromium.launch({ headless: true })
    const page = await browser.newPage({ ignoreHTTPSErrors: true })
    const navigation = await page.goto(baseUrl, { waitUntil: 'domcontentloaded' })
    assert(navigation && navigation.status() < 400,
      `compiled page returned ${navigation?.status()} through HTTPS: ${(await navigation?.text())?.slice(-2_000)}; server: ${output}`)
    const browserResponse = await page.evaluate(async () => {
      const response = await fetch('/_serverFn/invalid', { method: 'POST', body: '{}', signal: AbortSignal.timeout(5_000) })
      return { status: response.status, stale: response.headers.get('x-scope-stale-build') }
    })
    assert.deepEqual(browserResponse, { status: 409, stale: '1' }, 'same-origin HTTPS browser request for an unknown server function')
    await checkPresentationRunner(page, api, runner)

    const endpoint = `${baseUrl}/_serverFn/invalid`
    for (const headers of [
      { Origin: baseUrl },
      { Referer: `${baseUrl}/` },
      { 'Sec-Fetch-Site': 'same-origin' },
    ]) {
      const response = await api.get(endpoint, { headers })
      assert.equal(response.status(), 409, JSON.stringify(headers))
      assert.equal(response.headers()['x-scope-stale-build'], '1', JSON.stringify(headers))
    }
    for (const headers of [
      { Origin: `http://127.0.0.1:${proxy.address().port}` },
      { Origin: 'https://hostile.example' },
      { Origin: `${baseUrl}.hostile.example` },
      { Referer: 'https://hostile.example/path' },
      { Origin: 'https://hostile.example', 'x-forwarded-host': `127.0.0.1:${proxy.address().port}`, 'x-forwarded-proto': 'https' },
    ]) {
      const response = await api.get(endpoint, { headers })
      assert.equal(response.status(), 403, JSON.stringify(headers))
    }
  } catch (error) {
    error.message += `\nBuilt server output:\n${output}`
    throw error
  } finally {
    await api?.dispose()
    await browser?.close()
    if (proxy?.listening) await close(proxy)
    if (child && child.exitCode === null) {
      child.kill('SIGTERM')
      let killTimer
      try {
        await Promise.race([
          new Promise((resolve) => child.once('exit', resolve)),
          new Promise((resolve) => {
            killTimer = setTimeout(() => { child.kill('SIGKILL'); resolve() }, 3_000)
          }),
        ])
      } finally {
        clearTimeout(killTimer)
      }
    }
    rmSync(temporary, { recursive: true, force: true })
  }
})
