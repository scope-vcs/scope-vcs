import { createHash } from 'node:crypto'
import { presentationOrigin } from '../lib/presentation-origin'

export function presentationRunnerResponse(
  request: Request,
  html: string,
  runnerOrigin: string | undefined,
  parentOrigin: string | undefined,
) {
  const origin = presentationOrigin(runnerOrigin)
  if (!origin) return null
  const url = new URL(request.url)
  if (url.host !== new URL(origin).host) return null
  const parent = presentationOrigin(parentOrigin)
  if (!parent || parent === origin || url.pathname !== '/index.html') {
    return new Response(null, { status: 404 })
  }
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return new Response(null, { status: 405, headers: { allow: 'GET, HEAD' } })
  }
  return runnerResponse(html, parent, request.method === 'HEAD')
}

export function runnerResponse(html: string, ancestor: string, head = false) {
  return new Response(head ? null : html, { headers: {
    'content-type': 'text/html; charset=utf-8',
    'content-security-policy': `sandbox allow-scripts; frame-ancestors ${ancestor}; default-src 'none'; script-src ${onlyInlineScript(html)} blob:; style-src 'unsafe-inline'; img-src data:; media-src data:; font-src data:; worker-src 'none'; base-uri 'none'; form-action 'none'`,
    'referrer-policy': 'no-referrer',
    'x-content-type-options': 'nosniff',
    'cache-control': 'no-store',
  } })
}

function onlyInlineScript(html: string) {
  const script = /<script>([\s\S]*)<\/script>/.exec(html)?.[1] ?? ''
  return `'sha256-${createHash('sha256').update(script).digest('base64')}'`
}
