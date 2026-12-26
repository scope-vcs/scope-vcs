import { CSP_NONCE_HEADER } from './security-headers'

const HEAD = '<head>'
const REMOVE_BEFORE_HYDRATION = 'document.currentScript.previousSibling.remove();document.currentScript.remove()'

export function withImportMap<Options>(
  fetch: (request: Request, options?: Options) => Promise<Response> | Response,
  importMap: string,
) {
  if (!importMap) return fetch
  return async (request: Request, options?: Options) => {
    const response = await fetch(request, options)
    if (!response.body || !response.headers.get('content-type')?.startsWith('text/html')) return response
    const nonce = request.headers.get(CSP_NONCE_HEADER) ?? ''
    const scripts = Buffer.from(`<script type="importmap" nonce="${nonce}">${importMap}</script>`
      + `<script nonce="${nonce}">${REMOVE_BEFORE_HYDRATION}</script>`)
    return new Response(response.body.pipeThrough(insertedAtHeadStart(scripts)), response)
  }
}

function insertedAtHeadStart(insertion: Uint8Array) {
  let held: Buffer | null = Buffer.alloc(0)
  return new TransformStream<Uint8Array, Uint8Array>({
    transform(chunk, controller) {
      if (!held) {
        controller.enqueue(chunk)
        return
      }
      held = Buffer.concat([held, chunk])
      const head = held.indexOf(HEAD)
      if (head === -1) return
      const at = head + HEAD.length
      controller.enqueue(Buffer.concat([held.subarray(0, at), insertion, held.subarray(at)]))
      held = null
    },
    flush(controller) {
      if (held?.length) controller.enqueue(held)
    },
  })
}
