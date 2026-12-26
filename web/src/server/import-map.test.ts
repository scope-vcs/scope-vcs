import assert from 'node:assert/strict'
import { test } from 'node:test'

import { withImportMap } from './import-map'
import { CSP_NONCE_HEADER } from './security-headers'

const importMap = '{"imports":{"/assets/app-key.js":"/assets/app-content.js"}}'
const request = new Request('https://scope.example/', { headers: { [CSP_NONCE_HEADER]: 'n0nce' } })

function streamed(text: string, bytesPerChunk: number) {
  const bytes = new TextEncoder().encode(text)
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (let at = 0; at < bytes.length; at += bytesPerChunk) controller.enqueue(bytes.slice(at, at + bytesPerChunk))
      controller.close()
    },
  })
}

test('the import map precedes every script however the page is split into chunks', async () => {
  const before = '<!DOCTYPE html><html title="é"><head>'
  const after = '<link rel="modulepreload" href="/assets/app-content.js"/></head><body>é<head></body></html>'
  for (const bytesPerChunk of [1, 7, 1_000]) {
    const respond = withImportMap(() => new Response(streamed(before + after, bytesPerChunk), {
      status: 404,
      headers: { 'content-type': 'text/html; charset=utf-8' },
    }), importMap)
    const response = await respond(request)
    assert.equal(response.status, 404)
    const html = await response.text()
    const head = `${before}<script type="importmap" nonce="n0nce">${importMap}</script><script nonce="n0nce">`
    assert.equal(html.slice(0, head.length), head)
    assert.equal(html.slice(-after.length - '</script>'.length), `</script>${after}`)
  }
})

test('data and bodiless responses are untouched', async () => {
  for (const original of [Response.json({ html: '<head>' }), new Response(null, { status: 307 })]) {
    assert.equal(await withImportMap(() => original, importMap)(request), original)
  }
})
