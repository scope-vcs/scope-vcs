export async function controlRepositoryEvents(page) {
  await page.addInitScript(() => {
    const originalFetch = window.fetch.bind(window)
    const streams = new Map()
    window.__scopeRepositoryStreamCount = () => streams.size
    const message = (repoId, kind) => {
      const event = { repo_id: repoId, incarnation_id: 'browser-test', version: 1, kind }
      return new TextEncoder().encode(`event: repo-change\ndata: ${JSON.stringify(event)}\n\n`)
    }
    window.__scopeEmitRepositoryEvent = (kind) => {
      for (const [stream, repoId] of streams) stream.enqueue(message(repoId, kind))
    }
    window.fetch = (input, init) => {
      const url = new URL(typeof input === 'string' ? input : input.url ?? String(input), location.href)
      if (!url.pathname.endsWith('/events')) return originalFetch(input, init)
      const body = new ReadableStream({
        start(controller) {
          streams.set(controller, url.pathname.split('/').slice(-3, -1).map(decodeURIComponent).join('/'))
          init?.signal?.addEventListener('abort', () => {
            streams.delete(controller)
            controller.close()
          }, { once: true })
        },
      })
      return Promise.resolve(new Response(body, { headers: { 'content-type': 'text/event-stream' } }))
    }
  })
  return async (kind) => {
    await page.waitForFunction(() => window.__scopeRepositoryStreamCount() > 0)
    await page.evaluate((kind) => window.__scopeEmitRepositoryEvent(kind), kind)
  }
}
