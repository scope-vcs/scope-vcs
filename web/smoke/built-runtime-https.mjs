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
import { waitForClientHydration } from './browser-smoke.mjs'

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

function forward(port, protocol, incoming, outgoing) {
  const upstream = httpRequest({
    hostname: '127.0.0.1',
    port,
    path: incoming.url,
    method: incoming.method,
    headers: {
      ...incoming.headers,
      'x-forwarded-proto': protocol,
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
}

async function checkMissingAssets(page, api) {
  const origin = new URL(page.url()).origin
  const hydrated = () => page.waitForFunction(() => Boolean(globalThis.__TSR_ROUTER__?.state.resolvedLocation))
  const script = await page.locator('script[type=module][src]').getAttribute('src')
  const found = await api.get(origin + script)
  assert.equal(found.status(), 200)
  assert.match(found.headers()['cache-control'], /immutable/)
  for (const [name, options] of [
    ['old-00000000.js'],
    ['old-00000000.js', { method: 'HEAD' }],
    ['old-00000000.js', { headers: { range: 'bytes=0-9' } }],
    ['old-00000000.js', { headers: { accept: 'text/html', 'if-none-match': '"old"' } }],
    ['old-00000000.css'],
    ['old-00000000.woff2'],
    ['nested/old-00000000.js'],
  ]) {
    const missing = await api.fetch(`${origin}/assets/${name}`, options)
    const label = `${name} ${JSON.stringify(options)}`
    assert.equal(missing.status(), 404, label)
    assert.equal(missing.headers()['cache-control'], 'no-store', label)
    assert.doesNotMatch(missing.headers()['content-type'], /html/, label)
  }

  let loads = 0
  const missing = { status: 404, headers: { 'cache-control': 'no-store' }, body: '' }
  page.on('response', (response) => {
    const request = response.request()
    if (request.isNavigationRequest() && request.frame() === page.mainFrame() && response.ok()) loads += 1
  })
  await page.route(origin + script, (route) => loads === 1 ? route.fulfill(missing) : route.continue())
  await page.goto(`${origin}/privacy`)
  await page.waitForFunction(() => performance.getEntriesByType('navigation')[0].type === 'reload')
  await hydrated()
  await page.waitForLoadState('networkidle')
  assert.equal(loads, 2, 'a page whose main script vanished during a release reloads itself once')

  const loaded = await page.evaluate(() => performance.getEntriesByType('resource').map(({ name }) => name))
  await page.unroute(origin + script)
  await page.route(`${origin}/assets/**`, (route) => loaded.includes(route.request().url()) ? route.continue() : route.fulfill(missing))
  loads = 0
  await page.getByRole('link', { name: 'Scope home' }).click()
  await page.getByText('Something went wrong').waitFor()
  await delay(750)
  assert.equal(loads, 1, 'an open tab reloads once for a page whose styles and script stay missing')
  await page.unroute(`${origin}/assets/**`)
  await page.reload()
  await page.getByRole('heading', { level: 1 }).waitFor()
}

async function checkDroppedConnection(page) {
  const { origin } = new URL(page.url())
  const scriptAskedAgain = Promise.withResolvers()
  let dropped = true
  await page.route(`${origin}/assets/**`, (route) => {
    if (!dropped) return route.continue()
    if (route.request().resourceType() === 'fetch' && route.request().url().endsWith('.js')) scriptAskedAgain.resolve()
    return route.abort('connectionclosed')
  })
  await page.goto(`${origin}/privacy`, { waitUntil: 'commit' })
  await scriptAskedAgain.promise
  await page.evaluate(() => { globalThis.openedBeforeTheDrop = true })
  dropped = false
  await page.waitForFunction(() => Boolean(globalThis.__TSR_ROUTER__?.state.resolvedLocation))
  await page.waitForFunction(() => [...document.styleSheets].every(({ cssRules }) => cssRules.length > 0))
  assert.equal(await page.evaluate(() => globalThis.openedBeforeTheDrop), true, 'a page whose connection dropped while it loaded recovers without a reload')
  await page.unroute(`${origin}/assets/**`)
}

async function checkPresentationRunner(page, api, origin) {
  assert.equal(await page.locator('html').getAttribute('data-presentation-origin'), origin)
  assert.equal((await api.get(origin + '/sign-in')).status(), 404)
  await page.goto(new URL('/dev/update-demo/requests/req_demo_ready?preview=presentation', page.url()).href)
  await page.waitForFunction(() => Boolean(globalThis.__TSR_ROUTER__?.state.resolvedLocation))
  const runnerUrl = origin + '/index.html'
  const held = Promise.withResolvers()
  await page.route(runnerUrl, route => held.resolve(route), { times: 1 })
  const file = (name, html) => ({ name, mimeType: 'text/html', buffer: Buffer.from(html) })
  await page.getByLabel('Local preview').setInputFiles([
    file('index.html', '<main><scope-title/><scope-visual name="sample"/><scope-changes/></main>'),
    file('sample.html', `<button>Measure</button><p></p><script>
      onmessage = e => document.querySelector('p').append(e.data)
      document.querySelector('p').append(typeof RTCPeerConnection)
      const blank = document.createElement('iframe')
      blank.style.width = 0
      document.body.append(blank)
      try { document.querySelector('p').append(typeof blank.contentWindow.RTCPeerConnection) } catch {}
      const connect = 'parent.postMessage(typeof RTCPeerConnection, "*")'
      const blob = URL.createObjectURL(new Blob([connect], { type: 'text/javascript' }))
      for (const script of ['<script>' + connect, '<script src="' + blob + '">']) {
        const nested = document.createElement('iframe')
        nested.srcdoc = script + '<\\/script>'
        nested.style.width = 0
        document.body.append(nested)
      }
      document.querySelector('button').onclick = e => e.target.textContent = self.origin + ':' + innerWidth
    </script>`),
  ])
  const route = await held.promise
  const title = page.getByRole('heading', { name: 'Add bounded retry timing' })
  const changes = page.locator('.presentation [data-control=changes] a').first()
  const before = await title.boundingBox()
  assert.equal(await changes.isVisible(), false, 'controls after a loading visual wait for its height')
  await route.continue()
  const visual = page.locator('iframe[title="sample"]')
  const button = visual.contentFrame().getByRole('button')
  for (const width of [390, 1280]) {
    await page.setViewportSize({ width, height: 800 })
    await button.click({ timeout: 5000 })
    assert.equal(await button.textContent(), `null:${(await visual.boundingBox()).width}`)
  }
  assert.equal((await title.boundingBox()).y, before.y, 'the request stays in place while the visual loads')
  await changes.waitFor()
  assert.equal(await visual.contentFrame().locator('p').textContent(), 'undefined', 'author code cannot open peer connections, even from a nested frame')
  let reached = 0
  const outside = createHttpServer((_, response) => { reached += 1; response.end() })
  await new Promise(resolve => outside.listen(0, '127.0.0.1', resolve))
  const outsideUrl = `http://127.0.0.1:${outside.address().port}/`
  await api.get(outsideUrl)
  assert.equal(reached, 1)
  await page.getByLabel('Local preview').setInputFiles([
    file('index.html', '<scope-visual name="leaves"/>'),
    file('leaves.html', `<p>Leaving</p><script>setTimeout(() => location = '${outsideUrl}', 200)</script>`),
  ])
  await page.getByRole('alert').filter({ hasText: /tried to leave the page/ }).waitFor()
  await close(outside)
  assert.equal(reached, 1, 'a visual cannot take the reader to another host')
}

async function checkIdleRequestFiles(browser, upstreamPort) {
  let seen = []
  let failing = false
  const server = createHttpServer((incoming, outgoing) => {
    const asset = incoming.url.startsWith('/assets/')
    const early = asset && incoming.headers['sec-fetch-dest'] === 'empty'
    const kind = early ? 'early' : asset ? 'asset' : incoming.url.startsWith('/_serverFn/') ? 'data' : 'other'
    const entry = { done: false, kind, url: incoming.url, visitor: incoming.headers['user-agent'] }
    outgoing.on('close', () => { entry.done = true })
    seen.push(entry)
    if (!failing || !early) return forward(upstreamPort, 'http', incoming, outgoing)
    if (seen.length % 2) return incoming.socket.destroy()
    outgoing.writeHead(404, { 'cache-control': 'no-store' })
    outgoing.end()
  })
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve))
  const origin = `http://localhost:${server.address().port}`
  const of = (kind, visitor = 'reader') => seen.filter((entry) => entry.kind === kind && entry.visitor === visitor).map(({ url }) => url)
  const quiet = async () => {
    for (let count = -1; count !== seen.length || seen.some(({ done, kind }) => !done && kind !== 'other');) {
      count = seen.length
      await delay(300)
    }
  }
  const openList = async (userAgent, prepare) => {
    const context = await browser.newContext({ userAgent })
    const page = await context.newPage()
    await prepare?.(page)
    await page.goto(`${origin}/dev/update-demo/requests`)
    const rows = page.locator('main a[href*="/requests/req_"]:visible')
    await waitForClientHydration(rows.first())
    return { close: () => context.close(), page, rows }
  }
  const openRequest = async (beforeClick) => {
    const errors = []
    let loads = 0
    const { close: leave, page, rows } = await openList('reader', (opened) => {
      opened.on('pageerror', (error) => errors.push(error.message))
      opened.on('domcontentloaded', () => { loads += 1 })
    })
    const deadline = Date.now() + 15_000
    while (of('early').length === 0) {
      assert(Date.now() < deadline, 'a list that has settled fetches the request page files')
      await delay(50)
    }
    await quiet()
    await beforeClick?.(rows)
    seen = []
    await page.locator('main a[href*="/requests/req_demo_ready"]:visible').first().click()
    await page.getByRole('heading', { name: 'Add bounded retry timing' }).waitFor()
    await page.getByRole('link', { name: /^Changes/ }).first().waitFor()
    await quiet()
    assert.equal(loads, 1, 'opening a request never reloads the page')
    assert.deepEqual(errors, [])
    const styles = await page.evaluate(() => [...document.styleSheets].map(({ href }) => href && new URL(href).pathname))
    await leave()
    return styles
  }
  try {
    const saver = await openList('saver', (page) => page.addInitScript(() =>
      Object.defineProperty(navigator, 'connection', { value: { saveData: true } })))
    await openRequest(async (rows) => {
      assert.deepEqual(of('early', 'saver'), [], 'a visitor who saves data fetches nothing early')
      const loaded = of('data').length
      for (const row of (await rows.all()).slice(0, 4)) await row.hover()
      await quiet()
      assert.equal(of('data').length, loaded, 'hovering rows asks for no data')
    })
    await saver.close()
    assert.deepEqual([...of('asset'), ...of('early')], [], 'an opened request finds every file already there')

    failing = true
    const styles = await openRequest()
    assert.deepEqual(of('early'), [])
    const files = of('asset')
    assert.ok(files.some((url) => url.endsWith('.js')), 'files that failed to arrive early load on the click')
    for (const url of files.filter((file) => file.endsWith('.css'))) assert.ok(styles.includes(url), `${url} styles the request`)
  } finally {
    await close(server)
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

    proxy = createHttpsServer({ key: readFileSync(key), cert: readFileSync(certificate) }, (incoming, outgoing) =>
      forward(upstreamPort, 'https', incoming, outgoing))
    await new Promise((resolve) => proxy.listen(port, '127.0.0.1', resolve))
    api = await playwrightRequest.newContext({ ignoreHTTPSErrors: true, timeout: 5_000 })
    browser = await chromium.launch({ headless: true })
    const page = await browser.newPage({ ignoreHTTPSErrors: true })
    const navigation = await page.goto(baseUrl, { waitUntil: 'domcontentloaded' })
    assert(navigation && navigation.status() < 400,
      `compiled page returned ${navigation?.status()} through HTTPS: ${(await navigation?.text())?.slice(-2_000)}; server: ${output}`)
    const html = await navigation.text()
    assert.ok(html.indexOf('type="importmap"') < html.indexOf('rel="modulepreload"'),
      'browsers without support for late import maps need it before any script or preload')
    assert.notEqual(html.indexOf('type="importmap"'), -1)
    assert.equal(await page.locator('script[type=importmap]').count(), 0, 'React would adopt the import map as its own first script')
    const browserResponse = await page.evaluate(async () => {
      const response = await fetch('/_serverFn/invalid', { method: 'POST', body: '{}', signal: AbortSignal.timeout(5_000) })
      return { status: response.status, stale: response.headers.get('x-scope-stale-build') }
    })
    assert.deepEqual(browserResponse, { status: 409, stale: '1' }, 'same-origin HTTPS browser request for an unknown server function')
    await checkMissingAssets(page, api)
    await checkDroppedConnection(page)
    await checkPresentationRunner(page, api, runner)
    await checkIdleRequestFiles(browser, upstreamPort)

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
