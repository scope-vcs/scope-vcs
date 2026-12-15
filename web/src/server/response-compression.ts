import { PassThrough, Readable } from 'node:stream'
import { pipeline } from 'node:stream/promises'
import type { ReadableStream as NodeReadableStream } from 'node:stream/web'
import * as zlib from 'node:zlib'

const COMPRESSIBLE_TYPES = [
  'application/javascript',
  'application/json',
  'application/x-tss-framed',
  'application/xml',
  'image/svg+xml',
  'text/',
]

type Encoding = 'zstd' | 'br' | 'gzip'

const { constants } = zlib
const ENCODINGS: readonly Encoding[] = ['zstd', 'br', 'gzip']

export function compressResponse(request: Request, response: Response) {
  const encoding = preferredEncoding(request.headers.get('accept-encoding'))

  if (
    request.method === 'HEAD' ||
    !response.body ||
    response.headers.has('content-encoding') ||
    response.headers.get('cache-control')?.includes('no-transform') ||
    response.status === 204 ||
    response.status === 304 ||
    !isCompressible(response.headers.get('content-type')) ||
    knownSmallBody(response)
  ) {
    return response
  }

  const headers = new Headers(response.headers)
  appendVary(headers, 'Accept-Encoding')
  if (!encoding) {
    return new Response(response.body, {
      headers,
      status: response.status,
      statusText: response.statusText,
    })
  }
  headers.set('content-encoding', encoding)
  headers.delete('content-length')

  return new Response(compressBody(response.body, encoding), {
    headers,
    status: response.status,
    statusText: response.statusText,
  })
}

function knownSmallBody(response: Response) {
  const length = response.headers.get('content-length')
  return length !== null && /^\d+$/.test(length) && Number(length) < 1_024
}

function compressBody(body: ReadableStream<Uint8Array>, encoding: Encoding) {
  const source = Readable.fromWeb(body as unknown as NodeReadableStream)
  const compressor = createCompressor(encoding)
  const output = new PassThrough()

  pipeline(source, compressor, output).catch((error) => {
    output.destroy(error instanceof Error ? error : new Error(String(error)))
  })

  return Readable.toWeb(output) as unknown as BodyInit
}

function createCompressor(encoding: Encoding) {
  switch (encoding) {
    case 'zstd':
      return zlib.createZstdCompress({
        params: { [constants.ZSTD_c_compressionLevel]: 3 },
        flush: constants.ZSTD_e_flush,
      })
    case 'br':
      return zlib.createBrotliCompress({
        params: { [constants.BROTLI_PARAM_QUALITY]: 4 },
        flush: constants.BROTLI_OPERATION_FLUSH,
      })
    case 'gzip':
      return zlib.createGzip({ flush: constants.Z_SYNC_FLUSH })
  }
}

function preferredEncoding(acceptEncoding: string | null): Encoding | null {
  if (!acceptEncoding) {
    return null
  }

  const weights = new Map<string, number>()
  for (const part of acceptEncoding.split(',')) {
    const [rawToken, ...rawParams] = part.trim().split(';')
    const token = rawToken?.trim().toLowerCase()
    if (token && (token === '*' || ENCODINGS.includes(token as Encoding))) {
      weights.set(token, parseQuality(rawParams))
    }
  }

  let preferred: Encoding | null = null
  let preferredQuality = 0
  for (const encoding of ENCODINGS) {
    const quality = acceptedQuality(weights, encoding)
    if (quality > preferredQuality) {
      preferred = encoding
      preferredQuality = quality
    }
  }
  return preferred
}

function acceptedQuality(weights: Map<string, number>, encoding: Encoding) {
  return weights.get(encoding) ?? weights.get('*') ?? 0
}

function parseQuality(params: string[]) {
  const qParam = params
    .map((param) => param.trim().toLowerCase())
    .find((param) => param.startsWith('q='))

  if (!qParam) {
    return 1
  }

  const parsed = Number(qParam.slice(2))
  if (!Number.isFinite(parsed)) {
    return 0
  }
  return Math.max(0, Math.min(parsed, 1))
}

function isCompressible(contentType: string | null) {
  if (!contentType || contentType.startsWith('text/event-stream')) {
    return false
  }
  return COMPRESSIBLE_TYPES.some((type) => contentType.startsWith(type))
}

function appendVary(headers: Headers, value: string) {
  const current = headers.get('vary')
  if (!current) {
    headers.set('vary', value)
    return
  }

  const lowerValue = value.toLowerCase()
  const values = current.split(',').map((part) => part.trim().toLowerCase())
  if (!values.includes('*') && !values.includes(lowerValue)) {
    headers.set('vary', `${current}, ${value}`)
  }
}
