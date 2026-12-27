import { createHash } from 'node:crypto'

export const SERVER_FUNCTION_PATH = '/_serverFn/'

export async function revalidateServerFunction(request: Request, response: Response) {
  if (
    request.method !== 'GET' ||
    response.status !== 200 ||
    !new URL(request.url).pathname.startsWith(SERVER_FUNCTION_PATH) ||
    response.headers.get('content-type')?.split(';', 1)[0]?.trim() !== 'application/json' ||
    response.headers.has('cache-control') ||
    response.headers.has('etag')
  ) {
    return response
  }

  const body = await response.arrayBuffer()
  const headers = new Headers(response.headers)
  const etag = `W/"${createHash('sha256').update(new Uint8Array(body)).digest('hex').slice(0, 32)}"`
  headers.set('etag', etag)
  headers.set('cache-control', 'private, no-cache')
  const held = request.headers.get('if-none-match')?.split(',').some((tag) => tag.trim() === etag)
  if (!held) return new Response(body, { headers, status: response.status, statusText: response.statusText })

  headers.delete('content-length')
  headers.delete('content-type')
  return new Response(null, { headers, status: 304 })
}
