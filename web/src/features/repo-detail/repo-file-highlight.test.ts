import assert from 'node:assert/strict'
import test from 'node:test'
import type { RepoFileContentResponse } from '../../api/types.generated'
import type { CodeRenderWorkerResult } from '../code-render/code-render-contract'
import { CodeRenderTransientError } from '../code-render/code-render-worker-pool'
import { createRepoFileHighlighter } from './repo-file-highlight'

function textFile(overrides: Partial<RepoFileContentResponse> = {}): RepoFileContentResponse {
  return {
    content: { kind: 'text', text: 'const x = 1\n' },
    label: 'public',
    oid: 'oid-1',
    path: 'src/app.ts',
    size_bytes: 16,
    ...overrides,
  }
}

test('returns plain file immediately, streams highlight, and recovers after transient failure', async () => {
  let calls = 0
  let resolveRender!: (value: CodeRenderWorkerResult) => void
  const prepare = createRepoFileHighlighter({
    isolatedRender: async () => {
      calls += 1
      if (calls === 1) {
        return new Promise((resolve) => {
          resolveRender = resolve
        })
      }
      if (calls === 2) throw new CodeRenderTransientError('busy')
      return { html: '<pre>recovered</pre>', kind: 'html' }
    },
  })

  const first = prepare(textFile())
  assert.equal(first.file.highlightedHtml, null)
  assert.ok(first.pendingHighlight)
  resolveRender({ html: '<pre>highlighted</pre>', kind: 'html' })
  assert.equal(await first.pendingHighlight, '<pre>highlighted</pre>')

  const failed = prepare(textFile({ oid: 'oid-transient' }))
  assert.equal(await failed.pendingHighlight, null)

  const recovered = prepare(textFile({ oid: 'oid-transient' }))
  assert.equal(await recovered.pendingHighlight, '<pre>recovered</pre>')
})
