import assert from 'node:assert/strict'
import test from 'node:test'
import { createRepoFileHighlighter } from './repo-file-highlight'

const file = {
  path: '/app.ts', oid: 'oid', label: 'public', size_bytes: 3,
  content: { kind: 'text' as const, text: 'x()' },
}

test('source is ready while a bounded number of highlights are pending', async () => {
  const render = createRepoFileHighlighter({
    isolatedRender: async () => ({ kind: 'html', html: '<pre>x()</pre>' }),
  })
  const first = render(file)
  assert.equal(first.content, file.content)
  assert.equal(first.highlightedHtml, null)
  const second = render(file)
  assert.equal(render(file).pendingHighlight, undefined)
  assert.equal(await first.pendingHighlight, '<pre>x()</pre>')
  assert.equal(await second.pendingHighlight, '<pre>x()</pre>')
  assert.equal(await render(file).pendingHighlight, '<pre>x()</pre>')
})

test('aborted highlighting leaves the source available and markdown skips the worker', async () => {
  const controller = new AbortController()
  const render = createRepoFileHighlighter({
    isolatedRender: async () => ({ kind: 'html', html: 'late' }),
  })
  assert.equal(render({ ...file, path: 'README.md' }).pendingHighlight, undefined)
  const source = render(file, controller.signal)
  controller.abort()
  assert.equal(await source.pendingHighlight, null)
  assert.equal(source.content, file.content)
})

test('completed highlights are reused by path and oid while errors are not cached', async () => {
  let calls = 0
  const render = createRepoFileHighlighter({
    isolatedRender: async (input) => {
      calls += 1
      if (calls === 1) return { kind: 'error' }
      return { kind: 'html', html: `<pre>${input.path}:${calls}</pre>` }
    },
  })

  assert.equal(await render(file).pendingHighlight, null)
  assert.equal(calls, 1)

  const second = render(file)
  assert.equal(second.highlightedHtml, null)
  assert.equal(await second.pendingHighlight, '<pre>/app.ts:2</pre>')
  assert.equal(calls, 2)

  const cached = render(file)
  assert.equal(cached.highlightedHtml, null)
  assert.equal(await cached.pendingHighlight, '<pre>/app.ts:2</pre>')
  assert.equal(calls, 2)

  const updated = render({ ...file, oid: 'oid-2' })
  assert.equal(await updated.pendingHighlight, '<pre>/app.ts:3</pre>')
  assert.equal(calls, 3)
})
