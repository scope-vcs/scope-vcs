import { serverLog } from './log'
import { isIP } from 'node:net'
import { sanitizeCapture, type CaptureResult } from '../analytics/privacy'
import { publicRequestOrigin } from './public-origin'
import type { AnalyticsEnvironment, AnalyticsRuntimeConfig } from '../analytics/bootstrap'

const MAX_REQUEST_BYTES = 1024 * 1024
const MAX_RESPONSE_BYTES = 64 * 1024
const REQUEST_TIMEOUT_MS = 5_000

type FetchAnalyticsUpstream = (
  input: string | URL | Request,
  init?: RequestInit,
) => Promise<Response>

export type AnalyticsProxyOptions = {
  fetchUpstream?: FetchAnalyticsUpstream
  observeDelivery?: (observation: AnalyticsDeliveryObservation) => void
  timeoutMs?: number
  runtime?: Readonly<Record<string, string | undefined>>
}

type AnalyticsDeliveryObservation = {
  durationMs: number
  status: number
}

export async function proxyAnalyticsCapture(
  request: Request,
  config: AnalyticsServerConfig,
  options: AnalyticsProxyOptions = {},
) {
  const startedAt = performance.now()
  const fetchUpstream = options.fetchUpstream ?? fetch
  const finish = (response: Response) => {
    observeDelivery(options.observeDelivery, {
      durationMs: Math.max(0, Math.round(performance.now() - startedAt)),
      status: response.status,
    })
    return response
  }
  const contentLength = request.headers.get('content-length')
  if (contentLength && /^\d+$/.test(contentLength) && Number(contentLength) > MAX_REQUEST_BYTES) {
    return finish(proxyResponse('Analytics request is too large.', 413))
  }
  if (request.headers.has('content-encoding')) {
    return finish(proxyResponse('Unsupported analytics encoding.', 415))
  }

  const controller = new AbortController()
  const timeout = setTimeout(
    () => controller.abort(),
    options.timeoutMs ?? REQUEST_TIMEOUT_MS,
  )
  try {
    let body: Uint8Array<ArrayBuffer> | null
    try {
      body = await readBoundedBody(request, MAX_REQUEST_BYTES, controller.signal)
    } catch {
      return finish(controller.signal.aborted
        ? proxyResponse('Analytics request timed out.', 408)
        : proxyResponse('Invalid analytics request.', 400))
    }
    if (!body) return finish(proxyResponse('Analytics request is too large.', 413))

    const runtime = options.runtime ?? process.env
    const clientIp = analyticsClientIp(request, runtime)
    const capture = prepareCapture(body, publicRequestOrigin(request.url, runtime.RAILWAY_ENVIRONMENT_ID), config, clientIp)
    if (!capture) return finish(proxyResponse('Invalid analytics event.', 400))
    const headers = new Headers({ 'content-type': 'application/json' })
    if (clientIp) headers.set('x-forwarded-for', clientIp)

    try {
      const upstream = await fetchUpstream(config.upstreamUrl, {
        body: JSON.stringify(capture),
        headers,
        method: 'POST',
        redirect: 'manual',
        signal: controller.signal,
      })
      const response = await upstreamResponse(upstream, controller.signal)
      return finish(response ?? proxyResponse('Analytics upstream response is too large.', 502))
    } catch {
      return finish(proxyResponse(
        controller.signal.aborted ? 'Analytics upstream timed out.' : 'Analytics upstream unavailable.',
        controller.signal.aborted ? 504 : 502,
      ))
    }
  } finally {
    clearTimeout(timeout)
  }
}

function observeDelivery(
  observer: AnalyticsProxyOptions['observeDelivery'],
  observation: AnalyticsDeliveryObservation,
) {
  try {
    if (observer) {
      observer(observation)
    } else if (observation.status >= 500) {
      serverLog('warn', '[analytics-proxy] delivery failed', observation)
    }
  } catch {}
}

function analyticsClientIp(request: Request, runtime: NonNullable<AnalyticsProxyOptions['runtime']>) {
  if (
    runtime.SCOPE_ANALYTICS_GEOIP !== 'enabled'
    || !runtime.RAILWAY_ENVIRONMENT_ID
    || request.headers.get('sec-gpc') === '1'
    || request.headers.get('dnt') === '1'
  ) return null

  const address = request.headers.get('x-real-ip')?.trim()
  return address && isIP(address) ? address : null
}

function prepareCapture(
  body: Uint8Array,
  origin: string,
  config: AnalyticsServerConfig,
  clientIp: string | null,
) {
  try {
    const capture: unknown = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(body))
    if (
      !capture || typeof capture !== 'object'
      || !('event' in capture) || typeof capture.event !== 'string'
      || !('uuid' in capture) || typeof capture.uuid !== 'string'
      || !('properties' in capture) || !capture.properties
      || typeof capture.properties !== 'object' || Array.isArray(capture.properties)
      || !('distinct_id' in capture.properties)
      || typeof capture.properties.distinct_id !== 'string'
      || !capture.properties.distinct_id
    ) return null

    const event: CaptureResult = {
      event: capture.event,
      uuid: capture.uuid,
      properties: capture.properties,
      ...('timestamp' in capture && typeof capture.timestamp === 'string'
        ? { timestamp: capture.timestamp } : {}),
    }
    const sanitized = sanitizeCapture(event, origin)
    if (!sanitized) return null
    sanitized.properties.token = config.token
    sanitized.properties.environment = config.environment
    sanitized.properties.release = config.release
    sanitized.properties.source = 'browser'
    sanitized.properties.$geoip_disable = !clientIp
    if (clientIp) sanitized.properties.$ip = clientIp
    return sanitized
  } catch {
    return null
  }
}

async function upstreamResponse(upstream: Response, signal: AbortSignal) {
  const contentLength = upstream.headers.get('content-length')
  if (contentLength && /^\d+$/.test(contentLength) && Number(contentLength) > MAX_RESPONSE_BYTES) {
    await upstream.body?.cancel()
    return null
  }

  const body = upstream.body
    ? await readBoundedStream(upstream.body, MAX_RESPONSE_BYTES, signal)
    : new Uint8Array()
  if (!body) return null

  const headers = new Headers({ 'cache-control': 'no-store' })
  for (const name of ['content-type', 'retry-after']) {
    const value = upstream.headers.get(name)
    if (value) headers.set(name, value)
  }

  return new Response(body.byteLength > 0 ? body.buffer : null, {
    headers,
    status: upstream.status,
    statusText: upstream.statusText,
  })
}

function proxyResponse(message: string, status: number) {
  return new Response(message, {
    headers: {
      'cache-control': 'no-store',
      'content-type': 'text/plain; charset=utf-8',
    },
    status,
  })
}

async function readBoundedBody(
  request: Request,
  maximumBytes: number,
  signal: AbortSignal,
): Promise<Uint8Array<ArrayBuffer> | null> {
  return request.body
    ? readBoundedStream(request.body, maximumBytes, signal)
    : new Uint8Array()
}

async function readBoundedStream(
  stream: ReadableStream<Uint8Array>,
  maximumBytes: number,
  signal: AbortSignal,
): Promise<Uint8Array<ArrayBuffer> | null> {
  const chunks: Uint8Array[] = []
  const reader = stream.getReader()
  let byteLength = 0
  const cancelRead = () => {
    void reader.cancel(signal.reason).catch(() => {})
  }

  signal.addEventListener('abort', cancelRead, { once: true })
  try {
    if (signal.aborted) cancelRead()
    signal.throwIfAborted()

    while (true) {
      const { done, value } = await reader.read()
      signal.throwIfAborted()
      if (done) break
      byteLength += value.byteLength
      if (byteLength > maximumBytes) {
        await reader.cancel()
        return null
      }
      chunks.push(value)
    }
  } finally {
    signal.removeEventListener('abort', cancelRead)
    reader.releaseLock()
  }

  const body = new Uint8Array(byteLength)
  let offset = 0
  for (const chunk of chunks) {
    body.set(chunk, offset)
    offset += chunk.byteLength
  }
  return body
}

export async function analyticsEndpointResponse(
  request: Request,
  options: AnalyticsProxyOptions = {},
) {
  const url = new URL(request.url)
  if (url.pathname !== '/e' && !url.pathname.startsWith('/e/')) return null

  const config = getAnalyticsServerConfig(url, options.runtime)
  if (url.pathname === '/e/config') {
    if (request.method !== 'GET') return methodNotAllowed('GET')
    return Response.json(publicAnalyticsConfig(config), {
      headers: { 'cache-control': 'no-store' },
    })
  }

  if (url.pathname !== '/e/e/') return endpointResponse('Not found.', 404)
  if (request.method !== 'POST') return methodNotAllowed('POST')
  if (!config) return endpointResponse('Not found.', 404)
  return proxyAnalyticsCapture(request, config, options)
}

function methodNotAllowed(method: string) {
  const response = endpointResponse('Method not allowed.', 405)
  response.headers.set('allow', method)
  return response
}

function endpointResponse(message: string, status: number) {
  return new Response(message, {
    headers: { 'cache-control': 'no-store' },
    status,
  })
}

type RuntimeEnvironment = Readonly<Record<string, string | undefined>>

type AnalyticsServerConfig = AnalyticsRuntimeConfig & {
  token: string
  upstreamUrl: string
}

const DEFAULT_POSTHOG_HOST = 'https://us.i.posthog.com'

function getAnalyticsServerConfig(
  requestUrl: string | URL,
  runtime: RuntimeEnvironment = process.env,
): AnalyticsServerConfig | null {
  const environment = analyticsEnvironment(runtime.SCOPE_ANALYTICS_ENVIRONMENT)
  const origin = canonicalOrigin(runtime.SCOPE_ANALYTICS_ORIGIN)
  const token = trimmed(runtime.POSTHOG_PROJECT_TOKEN)
  const upstreamUrl = captureUpstreamUrl(runtime.POSTHOG_HOST)

  if (
    !environment ||
    !origin ||
    !token ||
    !upstreamUrl ||
    publicRequestOrigin(requestUrl, runtime.RAILWAY_ENVIRONMENT_ID) !== origin ||
    !deploymentMatches(environment, runtime.RAILWAY_ENVIRONMENT_NAME)
  ) {
    return null
  }

  return {
    environment,
    release: trimmed(runtime.SCOPE_ANALYTICS_RELEASE),
    token,
    upstreamUrl,
  }
}

function publicAnalyticsConfig(
  config: AnalyticsServerConfig | null,
): AnalyticsRuntimeConfig | null {
  return config && { environment: config.environment, release: config.release }
}

function analyticsEnvironment(value: string | undefined): AnalyticsEnvironment | null {
  const normalized = trimmed(value)
  return normalized === 'production' || normalized === 'test' ? normalized : null
}

function canonicalOrigin(value: string | undefined) {
  const normalized = trimmed(value)
  if (!normalized) return null

  const url = httpUrl(normalized)
  return url && url.pathname === '/' ? url.origin : null
}

function captureUpstreamUrl(value: string | undefined) {
  const url = httpUrl(trimmed(value) ?? DEFAULT_POSTHOG_HOST)
  return url && `${url.origin}${url.pathname.replace(/\/+$/, '')}/e/`
}

function httpUrl(value: string) {
  try {
    const url = new URL(value)
    if (
      (url.protocol !== 'https:' && url.protocol !== 'http:') ||
      url.username ||
      url.password ||
      url.search ||
      url.hash
    ) {
      return null
    }
    return url
  } catch {
    return null
  }
}

function deploymentMatches(
  environment: AnalyticsEnvironment,
  railwayEnvironment: string | undefined,
) {
  const railway = trimmed(railwayEnvironment)
  if (!railway) return true
  return environment === 'production' ? railway === 'production' : railway !== 'production'
}

function trimmed(value: string | undefined) {
  const result = value?.trim()
  return result === undefined || result === '' ? null : result
}
