import assert from 'node:assert/strict'
import test from 'node:test'
import { proxyAttachmentMedia, type AttachmentMediaProxyTarget } from './attachment-media-proxy'

const originalTarget = { attachmentId: 'att_1', kind: 'original', owner: 'owner', repo: 'repo', requestId: 'req_1' } as const
const derivativeTarget = { ...originalTarget, derivativeId: 'der_1', kind: 'derivative' } as const
const derivativeUrl = 'https://scopevcs.com/api/media/owner/repo/req_1/att_1/derivatives/der_1'

function proxy(
  url: string,
  fetchUpstream: typeof fetch,
  { headers, target = derivativeTarget, token = 'token' }: {
    headers?: HeadersInit
    target?: AttachmentMediaProxyTarget
    token?: string | null
  } = {},
) {
  return proxyAttachmentMedia(new Request(url, { headers }), target, {
    apiBaseUrl: () => 'http://api.internal:8080',
    fetchUpstream,
    readToken: () => Promise.resolve(token),
  })
}

const upstream = (body: string | null, init: ResponseInit) => () => Promise.resolve(new Response(body, init))

test('rejects derivative requests without a cache key with 404 no-store', async () => {
  let called = false
  const response = await proxy(derivativeUrl, () => {
    called = true
    return Promise.resolve(new Response('ok'))
  })
  assert.equal(called, false)
  assert.equal(response.status, 404)
  assert.equal(response.headers.get('cache-control'), 'no-store')
  assert.equal(response.headers.get('content-security-policy'), "default-src 'none'; sandbox")
  assert.equal(response.headers.get('cross-origin-resource-policy'), 'same-origin')
  assert.equal(response.headers.get('x-content-type-options'), 'nosniff')
})

test('streams derivatives with forwarded auth, range headers, cache control, and sandbox CSP', async () => {
  const captured = { headers: new Headers(), url: '' }
  const response = await proxy(`${derivativeUrl}?k=abc123`, (input, init) => {
    captured.url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url
    captured.headers = new Headers(init?.headers)
    return Promise.resolve(new Response('webp', {
      headers: {
        'accept-ranges': 'bytes',
        'cache-control': 'private, max-age=31536000, immutable, no-transform',
        'content-length': '4',
        'content-range': 'bytes 0-3/10',
        'content-type': 'image/webp',
        etag: '"sha"',
      },
      status: 206,
    }))
  }, { headers: { 'if-range': '"sha"', range: 'bytes=0-3' }, token: 'clerk-jwt' })
  assert.equal(
    captured.url,
    'http://api.internal:8080/v1/repos/owner/repo/requests/req_1/attachments/att_1/derivatives/der_1?k=abc123',
  )
  assert.equal(captured.headers.get('authorization'), 'Bearer clerk-jwt')
  assert.equal(captured.headers.get('range'), 'bytes=0-3')
  assert.equal(captured.headers.get('if-range'), '"sha"')
  assert.equal(response.status, 206)
  assert.equal(response.headers.get('cache-control'), 'private, max-age=31536000, immutable, no-transform')
  assert.equal(response.headers.get('content-disposition'), null)
  assert.equal(response.headers.get('content-security-policy'), "default-src 'none'; sandbox")
  assert.equal(response.headers.get('cross-origin-resource-policy'), 'same-origin')
  assert.equal(await response.text(), 'webp')
})

test('forces attachment disposition for non-allowlisted derivative content types and originals', async () => {
  const svg = await proxy(
    `${derivativeUrl}?k=abc`,
    upstream('<svg/>', { headers: { 'content-type': 'image/svg+xml' }, status: 200 }),
    { token: null },
  )
  assert.equal(svg.status, 200)
  assert.equal(svg.headers.get('content-disposition'), 'attachment')

  const original = await proxy(
    'https://scopevcs.com/api/media/owner/repo/req_1/att_1/original',
    upstream('raw', { headers: { 'cache-control': 'public, max-age=60', 'content-type': 'image/jpeg' }, status: 200 }),
    { target: originalTarget },
  )
  assert.equal(original.status, 200)
  assert.equal(original.headers.get('cache-control'), 'private, no-store')
  assert.equal(original.headers.get('content-disposition'), 'attachment')
})

test('passes 304 without body and marks upstream errors no-store', async () => {
  const notModified = await proxy(`${derivativeUrl}?k=abc`, upstream(null, {
    headers: { 'cache-control': 'private, max-age=31536000, immutable, no-transform', etag: '"sha"' },
    status: 304,
  }), { headers: { 'if-none-match': '"sha"' } })
  assert.equal(notModified.status, 304)
  assert.equal(notModified.body, null)
  assert.equal(notModified.headers.get('etag'), '"sha"')

  const forbidden = await proxy(`${derivativeUrl}?k=abc`, upstream('nope', { status: 404 }), { token: null })
  assert.equal(forbidden.status, 404)
  assert.equal(forbidden.headers.get('cache-control'), 'no-store')

  const unsatisfiable = await proxy(`${derivativeUrl}?k=abc`, upstream(null, {
    headers: { 'accept-ranges': 'bytes', 'content-range': 'bytes */10' },
    status: 416,
  }), { headers: { range: 'bytes=999-' } })
  assert.equal(unsatisfiable.status, 416)
  assert.equal(unsatisfiable.headers.get('cache-control'), 'no-store')
  assert.equal(unsatisfiable.headers.get('content-range'), 'bytes */10')
  assert.equal(unsatisfiable.headers.get('accept-ranges'), 'bytes')
})
