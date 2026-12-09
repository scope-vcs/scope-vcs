import { clerkApiTokenTemplate, getApiConnection } from '../api/client'
import { ApiRouteTemplates, buildApiPath } from '../api/types.generated'

const INLINE_DERIVATIVE_TYPES = new Set([
  'image/avif',
  'image/gif',
  'image/jpeg',
  'image/png',
  'image/webp',
  'video/mp4',
  'video/webm',
])

const FORWARDED_REQUEST_HEADERS = ['range', 'if-range', 'if-none-match'] as const
const FORWARDED_RESPONSE_HEADERS = [
  'accept-ranges',
  'cache-control',
  'content-disposition',
  'content-length',
  'content-range',
  'content-type',
  'etag',
] as const

const MEDIA_CSP = "default-src 'none'; sandbox"

export type AttachmentMediaProxyTarget =
  | {
    attachmentId: string
    derivativeId: string
    kind: 'derivative'
    owner: string
    repo: string
    requestId: string
  }
  | {
    attachmentId: string
    kind: 'original'
    owner: string
    repo: string
    requestId: string
  }

export type AttachmentMediaProxyDeps = {
  apiBaseUrl?: () => string
  fetchUpstream?: typeof fetch
  readToken?: () => Promise<string | null>
}

export async function proxyAttachmentMedia(
  request: Request,
  target: AttachmentMediaProxyTarget,
  deps: AttachmentMediaProxyDeps = {},
): Promise<Response> {
  const method = request.method.toUpperCase()
  if (method !== 'GET' && method !== 'HEAD') {
    return errorResponse(405)
  }

  let cacheKey: string | null = null
  if (target.kind === 'derivative') {
    const provided = new URL(request.url).searchParams.get('k')?.trim() ?? ''
    if (!provided) {
      return errorResponse(404)
    }
    cacheKey = provided
  }

  const readToken = deps.readToken ?? defaultReadToken
  const apiBaseUrl = deps.apiBaseUrl ?? (() => getApiConnection('loading attachment media'))
  const fetchUpstream = deps.fetchUpstream ?? fetch

  const upstreamHeaders = new Headers()
  const token = await readToken()
  if (token) {
    upstreamHeaders.set('authorization', `Bearer ${token}`)
  }
  for (const name of FORWARDED_REQUEST_HEADERS) {
    const value = request.headers.get(name)
    if (value) upstreamHeaders.set(name, value)
  }

  const upstreamPath = target.kind === 'derivative'
    ? `${buildApiPath(ApiRouteTemplates.repoRequestAttachmentDerivative, {
      attachment_id: target.attachmentId,
      derivative_id: target.derivativeId,
      owner: target.owner,
      repo: target.repo,
      request_id: target.requestId,
    })}?k=${encodeURIComponent(cacheKey ?? '')}`
    : buildApiPath(ApiRouteTemplates.repoRequestAttachmentOriginal, {
      attachment_id: target.attachmentId,
      owner: target.owner,
      repo: target.repo,
      request_id: target.requestId,
    })

  let upstream: Response
  try {
    upstream = await fetchUpstream(`${apiBaseUrl()}${upstreamPath}`, {
      headers: upstreamHeaders,
      method,
      redirect: 'manual',
      signal: request.signal,
    })
  } catch {
    return errorResponse(request.signal.aborted ? 499 : 502)
  }

  if (upstream.status !== 200 && upstream.status !== 206 && upstream.status !== 304) {
    void upstream.body?.cancel().catch(() => {})
    const status = upstream.status >= 400 && upstream.status <= 599 ? upstream.status : 502
    const extraHeaders = status === 416 ? rangeErrorHeaders(upstream.headers) : undefined
    return errorResponse(status, extraHeaders)
  }

  const headers = baseSecurityHeaders()
  for (const name of FORWARDED_RESPONSE_HEADERS) {
    const value = upstream.headers.get(name)
    if (value) headers.set(name, value)
  }

  if (target.kind === 'original') {
    headers.set('cache-control', 'private, no-store')
    const disposition = headers.get('content-disposition')
    if (!disposition || !disposition.toLowerCase().startsWith('attachment')) {
      headers.set('content-disposition', 'attachment')
    }
  } else if (upstream.status !== 304) {
    const contentType = normalizedMediaType(headers.get('content-type'))
    if (!contentType || !INLINE_DERIVATIVE_TYPES.has(contentType)) {
      headers.set('content-disposition', 'attachment')
    }
  }

  const body = method === 'HEAD' || upstream.status === 304 ? null : upstream.body
  return new Response(body, {
    headers,
    status: upstream.status,
  })
}

async function defaultReadToken() {
  const { readClerkApiToken } = await import('./clerk-api-token')
  return readClerkApiToken(clerkApiTokenTemplate())
}

function normalizedMediaType(value: string | null) {
  const mediaType = value?.split(';')[0]?.trim().toLowerCase() ?? ''
  return mediaType.length > 0 ? mediaType : null
}

function baseSecurityHeaders() {
  return new Headers({
    'content-security-policy': MEDIA_CSP,
    'cross-origin-resource-policy': 'same-origin',
    'x-content-type-options': 'nosniff',
  })
}

function rangeErrorHeaders(upstream: Headers): Record<string, string> {
  const headers: Record<string, string> = {}
  for (const name of ['content-range', 'accept-ranges'] as const) {
    const value = upstream.get(name)
    if (value) headers[name] = value
  }
  return headers
}

function errorResponse(status: number, extraHeaders?: Record<string, string>) {
  const headers = baseSecurityHeaders()
  headers.set('cache-control', 'no-store')
  if (extraHeaders) {
    for (const [name, value] of Object.entries(extraHeaders)) {
      headers.set(name, value)
    }
  }
  return new Response(null, { headers, status })
}
