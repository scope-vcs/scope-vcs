import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { afterEach, test } from 'node:test'

import type { CliRelease } from './cli-installer-scripts'
import { cliInstallerResponse, configuredCliRelease } from './cli-installers'

const originalApiUrl = process.env.SCOPE_API_PUBLIC_URL
const targets = [
  { artifact: 'scope-x86_64-unknown-linux-gnu.tar.gz', os: 'linux', arch: 'x64' },
  { artifact: 'scope-aarch64-apple-darwin.tar.gz', os: 'macos', arch: 'arm64' },
  { artifact: 'scope-x86_64-pc-windows-msvc.tar.gz', os: 'windows', arch: 'x64' },
]
const release: CliRelease = {
  tag: 'cli-0123456789ab',
  artifacts: {
    'scope-x86_64-unknown-linux-gnu.tar.gz': 'a'.repeat(64),
    'scope-aarch64-apple-darwin.tar.gz': 'b'.repeat(64),
    'scope-x86_64-pc-windows-msvc.tar.gz': 'c'.repeat(64),
  },
}

afterEach(() => {
  if (originalApiUrl === undefined) delete process.env.SCOPE_API_PUBLIC_URL
  else process.env.SCOPE_API_PUBLIC_URL = originalApiUrl
})

function install(path: string, loaded: CliRelease | null = release) {
  return cliInstallerResponse(
    new Request(`https://cli.scope.example${path}`),
    targets,
    () => loaded,
  )
}

test('installers pin each binary to the release checksum and download through the tracked API route', async () => {
  process.env.SCOPE_API_PUBLIC_URL = 'https://api.scope.example/'

  const shell = await install('/install.sh')
  const powershell = await install('/install.ps1')

  assert.equal(shell?.status, 200)
  assert.equal(shell.headers.get('content-type'), 'text/x-shellscript; charset=utf-8')
  const sh = await shell.text()
  execFileSync('sh', ['-n'], { input: sh })
  assert.match(sh, /^download_url='https:\/\/api\.scope\.example\/cli\/downloads\/cli-0123456789ab'$/m)
  assert.match(sh, /Linux-x86_64\|Linux-amd64\)\n {4}artifact="scope-x86_64-unknown-linux-gnu\.tar\.gz"\n {4}expected="a{64}"/)
  assert.match(sh, /Darwin-arm64\|Darwin-aarch64\)\n {4}artifact="scope-aarch64-apple-darwin\.tar\.gz"\n {4}expected="b{64}"/)
  assert.match(sh, /curl -fsSL "\$download_url\/\$\{artifact\}\?installer=sh"/)
  assert.doesNotMatch(sh, /\.sha256|windows/)

  assert.equal(powershell?.status, 200)
  const ps1 = await powershell.text()
  assert.match(ps1, /\$artifact = "scope-x86_64-pc-windows-msvc\.tar\.gz"\n {4}\$expected = "c{64}"/)
  assert.match(ps1, /Invoke-WebRequest -Uri "\$downloadUrl\/\$\{artifact\}\?installer=ps1"/)
  assert.match(ps1, /^\$tar = Join-Path \$env:SystemRoot "System32\\tar\.exe"$/m)
  assert.match(ps1, /^ {2}& \$tar -xzf \$tmpPath -C \$stagePath$/m)
  assert.doesNotMatch(ps1, /\.sha256|apple-darwin/)
})

test('a new web deployment keeps serving the pinned release until new targets are published', async () => {
  const nextTargets = [
    ...targets,
    { artifact: 'new-linux.tar.gz', os: 'linux', arch: 'arm64' },
    { artifact: 'new-windows.tar.gz', os: 'windows', arch: 'arm64' },
  ]
  for (const path of ['/install.sh', '/install.ps1']) {
    const response = await cliInstallerResponse(
      new Request(`https://cli.scope.example${path}`),
      nextTargets,
      () => release,
    )
    assert.equal(response?.status, 200)
    assert.equal(await response.text(), await (await install(path))?.text())
  }
})

test('installers are unavailable without a release and refuse a release that lacks a checksum', async () => {
  assert.equal((await install('/install.sh', configuredCliRelease('')))?.status, 503)
  assert.equal(await install('/'), null)
  assert.deepEqual(configuredCliRelease(JSON.stringify(release)), release)
  assert.equal((await install('/install.sh', { ...release, artifacts: {} }))?.status, 503)
  await assert.rejects(
    () => install('/install.sh', {
      ...release,
      artifacts: { 'scope-x86_64-unknown-linux-gnu.tar.gz': 'invalid' },
    }),
    /no checksum for scope-x86_64-unknown-linux-gnu/,
  )
  await assert.rejects(
    () => install('/install.ps1', { ...release, tag: 'cli-$(injected)' }),
    /not a published CLI release/,
  )
  assert.throws(() => configuredCliRelease('{"tag":"cli-1"}'), /does not describe/)
})

test('a malformed release setting fails only the installers', async () => {
  const malformed = () => configuredCliRelease('{"tag":')
  const request = (path: string) =>
    cliInstallerResponse(
      new Request(`https://scope.example${path}`),
      targets,
      malformed,
    )

  assert.equal(await request('/owner/repo'), null)
  assert.equal((await request('/install.sh'))?.status, 503)
  assert.equal((await request('/install.ps1'))?.status, 503)
})

test('both installers follow the running API across a staged protocol bump and rollback', async (t) => {
  const next = {
    tag: 'cli-abcdef012345',
    artifacts: Object.fromEntries(targets.map(({ artifact }) => [artifact, 'd'.repeat(64)])),
  }
  t.mock.property(process, 'env', {
    SCOPE_API_PUBLIC_URL: 'https://api.scope.example',
    SCOPE_CLI_RELEASE: JSON.stringify(release),
    SCOPE_CLI_RELEASE_6: JSON.stringify(next),
  })
  let supported = 5
  t.mock.method(globalThis, 'fetch', async (url: string, init: RequestInit) => {
    const headers = new Headers(init.headers)
    if (
      url !== 'https://api.scope.example/v1/session' ||
      !headers.get('authorization')?.startsWith('Bearer scope_cli_') ||
      headers.has('x-scope-cli-protocol')
    ) {
      return new Response(null, { status: 401 })
    }
    return Response.json({
      code: 'cli_upgrade_required', fields: { supported_protocol: supported },
    }, { status: supported ? 426 : 503 })
  })

  for (const [protocol, pin] of [[0, null], [5, release], [6, next], [0, next], [5, release], [7, null], [0, null]] as const) {
    supported = protocol
    for (const path of ['/install.sh', '/install.ps1']) {
      const response = await cliInstallerResponse(new Request(`https://cli.scope.example${path}`), targets)
      assert.equal(response?.status, pin ? 200 : 503)
      assert.equal(response.headers.get('cache-control'), 'no-store')
      if (pin) assert.equal(await response.text(), await (await install(path, pin))?.text())
    }
  }
})

test('protocol 5 overrides the legacy pin and survives an outage for at most one minute', async (t) => {
  const pinned = { ...release, tag: 'cli-fedcba987654' }
  t.mock.property(process, 'env', {
    SCOPE_API_PUBLIC_URL: 'https://outage.scope.example',
    SCOPE_CLI_RELEASE: JSON.stringify(release),
    SCOPE_CLI_RELEASE_5: JSON.stringify(pinned),
  })
  t.mock.timers.enable({ apis: ['Date'] })
  const cancel = t.mock.fn()
  let status = 426
  t.mock.method(globalThis, 'fetch', async () => {
    if (status === 426) return Response.json({ code: 'cli_upgrade_required', fields: { supported_protocol: 5 } }, { status })
    return new Response(new ReadableStream({ cancel }), { status })
  })
  const installer = () => cliInstallerResponse(new Request('https://cli.scope.example/install.sh'), targets)
  const expected = await (await install('/install.sh', pinned))?.text()
  assert.equal(await (await installer())?.text(), expected)
  status = 503
  t.mock.timers.tick(59_999)
  assert.equal(await (await installer())?.text(), expected)
  t.mock.timers.tick(1)
  assert.equal((await installer())?.status, 503)
  assert.equal(cancel.mock.callCount(), 2)

  status = 426
  assert.equal((await installer())?.status, 200)
  status = 401
  assert.equal((await installer())?.status, 503)
  status = 503
  assert.equal((await installer())?.status, 503)
})

test('malformed upgrade responses cannot select an installer even with a recent protocol', async (t) => {
  t.mock.property(process, 'env', {
    SCOPE_API_PUBLIC_URL: 'https://malformed.scope.example',
    SCOPE_CLI_RELEASE_5: JSON.stringify(release),
  })
  const valid = { code: 'cli_upgrade_required', fields: { supported_protocol: 5 } }
  let body = JSON.stringify(valid)
  t.mock.method(globalThis, 'fetch', async () => new Response(body, { status: 426 }))
  const installer = () => cliInstallerResponse(new Request('https://cli.scope.example/install.sh'), targets)
  assert.equal((await installer())?.status, 200)
  const invalid = [
    '{',
    JSON.stringify({ ...valid, code: 'other' }),
    JSON.stringify({ ...valid, fields: { supported_protocol: '5' } }),
  ]
  for (body of invalid) {
    assert.equal((await installer())?.status, 503, body)
  }
})

test('overlapping installs share the probe so a late response cannot roll back the fallback pin', async (t) => {
  t.mock.property(process, 'env', {
    SCOPE_API_PUBLIC_URL: 'https://concurrent.scope.example',
    SCOPE_CLI_RELEASE_5: JSON.stringify(release),
  })
  const probe = t.mock.method(globalThis, 'fetch', async () =>
    Response.json({ code: 'cli_upgrade_required', fields: { supported_protocol: 5 } }, { status: 426 }))
  const installs = ['/install.sh', '/install.ps1'].map(path =>
    cliInstallerResponse(new Request(`https://cli.scope.example${path}`), targets))
  assert.deepEqual((await Promise.all(installs)).map(response => response?.status), [200, 200])
  assert.equal(probe.mock.callCount(), 1)
})
