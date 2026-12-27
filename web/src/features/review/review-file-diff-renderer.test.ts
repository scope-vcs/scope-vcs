import assert from 'node:assert/strict'
import test, { mock } from 'node:test'
import type { ReviewFileDiffResponse } from '../../api/types.generated'
import type { CodeRenderDiffInput, CodeRenderPatchInput } from '../code-render/code-render-contract'
import { CodeRenderTransientError } from '../code-render/code-render-worker-pool'
import { createReviewFileDiffRenderer, REVIEW_FILE_DIFF_RENDER_BUDGETS } from './review-file-diff-renderer'

function textDiff(oldText: string, newText: string): ReviewFileDiffResponse {
  return {
    kind: 'Modified',
    new_content: { kind: 'text', text: newText },
    new_mode: '100644',
    old_content: { kind: 'text', text: oldText },
    old_mode: '100644',
    old_path: null,
    patch: null,
    path: '/fixture.ts',
  }
}

function patchDiff(unified: string, oldLines: number, newLines: number): ReviewFileDiffResponse {
  const metrics = (lines: number) => ({ bytes: lines * 2, lines, max_line_bytes: 1 })
  return {
    ...textDiff('', ''),
    new_content: null,
    old_content: null,
    patch: { new_text: metrics(newLines), old_text: metrics(oldLines), unified },
  }
}

test('rejects input and line amplification before worker admission until a full render is requested', async () => {
  const isolatedRender = mock.fn(async (
    _input: CodeRenderDiffInput | CodeRenderPatchInput,
    _deadlineMs: number,
  ) => ({ kind: 'omitted' as const, reason: 'lines' as const }))
  const render = createReviewFileDiffRenderer({ isolatedRender })
  const amplified = (name: 'full' | 'standard') => {
    const budget = REVIEW_FILE_DIFF_RENDER_BUDGETS[name]
    const side = `${'x'.repeat(1_024)}\n`.repeat(Math.ceil(budget.maxInputBytes / 2 / 1_025))
    return [
      { diff: textDiff(side, side), reason: 'input' },
      { diff: textDiff('', 'x'.repeat(budget.maxInputLineBytes + 1)), reason: 'input' },
      { diff: textDiff('', '\n'.repeat(budget.maxInputLines + 1)), reason: 'lines' },
    ] as const
  }

  for (const budget of ['standard', 'full'] as const) {
    for (const { diff, reason } of amplified(budget)) {
      const result = await render(diff, budget)
      assert.deepEqual(result.presentation, { budget, kind: 'omitted', reason })
    }
  }
  assert.equal(isolatedRender.mock.callCount(), 0)

  const standard = amplified('standard')
  for (const { diff } of standard) {
    const result = await render(diff, 'full')
    assert.deepEqual(result.presentation, { budget: 'full', kind: 'omitted', reason: 'lines' })
  }
  assert.equal(isolatedRender.mock.callCount(), standard.length)
  const [input, deadlineMs] = isolatedRender.mock.calls[0]?.arguments ?? []
  assert.equal(deadlineMs, REVIEW_FILE_DIFF_RENDER_BUDGETS.full.deadlineMs)
  assert.equal(input?.budget.maxRenderedLines, REVIEW_FILE_DIFF_RENDER_BUDGETS.full.maxRenderedLines)
})

test('admits no queue, keeps full renders out of standard slots, and allows retry after a transient busy failure', async () => {
  const releases: Array<() => void> = []
  const state = { full: 0, standard: 0 }
  const render = createReviewFileDiffRenderer({
    isolatedRender: () => new Promise((resolveRender) => {
      releases.push(() => resolveRender({ kind: 'empty' }))
    }),
    state,
  })

  const first = render(textDiff('a', 'b'), 'standard')
  const second = render(textDiff('c', 'd'), 'standard')
  await assert.rejects(
    render(textDiff('e', 'f'), 'standard'),
    (error: unknown) => error instanceof CodeRenderTransientError &&
      error.failure === 'busy',
  )
  assert.equal(releases.length, 2)

  const full = render(textDiff('g', 'h'), 'full')
  await assert.rejects(
    render(textDiff('i', 'j'), 'full'),
    (error: unknown) => error instanceof CodeRenderTransientError &&
      error.failure === 'busy',
  )
  assert.equal(releases.length, 3)
  releases.pop()?.()
  await full

  releases.shift()?.()
  await first
  const retry = render(textDiff('e', 'f'), 'standard')
  assert.equal(releases.length, 2)
  releases.shift()?.()
  releases.shift()?.()
  await Promise.all([second, retry])
  assert.deepEqual(state, { full: 0, standard: 0 })
})

test('bounds cached presentation bytes and excludes canceled work', async () => {
  let renders = 0
  const render = createReviewFileDiffRenderer({
    isolatedRender: async () => {
      renders += 1
      return { kind: 'html', html: 'x'.repeat(256 * 1_024) }
    },
  })
  for (let index = 0; index < 17; index += 1) {
    await render(textDiff('a', `${index}`), 'standard')
  }
  await render(textDiff('a', '0'), 'standard')
  assert.equal(renders, 18)
  const controller = new AbortController()
  controller.abort()
  await assert.rejects(render(textDiff('a', '0'), 'standard', controller.signal), { name: 'AbortError' })
  assert.equal(renders, 18)
})

test('renders hunk patches with their whole-side line counts and the same input limits as texts', async () => {
  const inputs: Array<CodeRenderDiffInput | CodeRenderPatchInput> = []
  const render = createReviewFileDiffRenderer({
    isolatedRender: async (input) => {
      inputs.push(input)
      return { kind: 'html', html: 'rendered', plain: { lineCount: 1, rows: [] } }
    },
  })
  const unified = '--- a/fixture.ts\n+++ b/fixture.ts\n@@ -1,1 +1,1 @@\n-a\n+b\n'
  const result = await render(patchDiff(unified, 300, 301), 'standard')
  assert.deepEqual(result.presentation, { kind: 'html', html: 'rendered' })
  assert.deepEqual(inputs, [{
    budget: {
      maxHunks: REVIEW_FILE_DIFF_RENDER_BUDGETS.standard.maxHunks,
      maxOutputBytes: REVIEW_FILE_DIFF_RENDER_BUDGETS.standard.maxOutputBytes,
      maxRenderedLines: REVIEW_FILE_DIFF_RENDER_BUDGETS.standard.maxRenderedLines,
    },
    kind: 'patch',
    newLines: 301,
    oldLines: 300,
    patch: unified,
    path: '/fixture.ts',
  }])
  const forFirstPage = await render(patchDiff(unified, 300, 301), 'standard', undefined, true)
  assert.deepEqual(forFirstPage.presentation, { kind: 'html', html: 'rendered', plain: { lineCount: 1, rows: [] } })
  assert.equal(inputs.length, 1, 'identical patches reuse the cached presentation')

  await render(patchDiff(unified, 300, 302), 'standard')
  assert.equal(inputs.length, 2, 'patches with different whole-side line counts do not share a cache entry')

  const { maxInputLines } = REVIEW_FILE_DIFF_RENDER_BUDGETS.standard
  const tooLong = await render(patchDiff(unified, maxInputLines, 1), 'standard')
  assert.deepEqual(tooLong.presentation, { budget: 'standard', kind: 'omitted', reason: 'lines' })
  const wide = patchDiff(unified, 1, 1)
  if (!wide.patch) throw new Error('fixture')
  wide.patch.new_text.max_line_bytes = REVIEW_FILE_DIFF_RENDER_BUDGETS.standard.maxInputLineBytes + 1
  assert.deepEqual((await render(wide, 'standard')).presentation, {
    budget: 'standard',
    kind: 'omitted',
    reason: 'input',
  })
  assert.equal(inputs.length, 2)
})
