export function withCutRepliesReplaced(send: typeof fetch): typeof fetch {
  return async (input, init) => {
    const response = await send(input, init)
    if (!response.headers.has('etag') || response.headers.get('content-type') !== 'application/json') return response
    const text = await response.text()
    if (isWhole(text)) return new Response(text, response)
    return send(input, { ...init, cache: 'reload' })
  }
}

function isWhole(json: string) {
  try {
    JSON.parse(json)
    return true
  } catch {
    return false
  }
}
