import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import test from 'node:test'
import { Worker } from 'node:worker_threads'
import {
  codeTextMetrics,
  type CodeRenderPatchInput,
} from './code-render-contract'
import { createCodeRenderWorkerPool } from './code-render-worker-pool'

const COLD_MODULE_COMPILATION_DEADLINE_MS = 30_000

test('hunk patches render the same as the whole texts they came from, with the same lines in plain text', async (t) => {
  const workers: Worker[] = []
  const run = createCodeRenderWorkerPool(() => {
    const worker = new Worker(pathToFileURL(resolve(process.cwd(), 'src/features/code-render/code-render-worker.ts')))
    workers.push(worker)
    return worker
  }, 1, COLD_MODULE_COMPILATION_DEADLINE_MS)
  t.after(() => Promise.all(workers.map((worker) => worker.terminate())))
  const render = (input: Parameters<typeof run>[0]) => run(input, 10_000)
  const budget = { maxHunks: 64, maxOutputBytes: 256 * 1024, maxRenderedLines: 800 }
  const path = 'src/fixture.ts'
  const source = Array.from({ length: 200 }, (_, index) => `export const value${index + 1} = ${index + 1}\n`)
  const edited = [...source]
  edited[49] = 'export const value50 = "changed"\n'
  edited[119] = 'export const value120 = 0\n'
  edited[122] = 'export const value123 = 0\n'
  const cases: Array<[string, string, string, string]> = [
    ['two hunks with trailing context', source.join(''), edited.join(''), substitutionPatch(path, source, edited)],
    [
      'code that looks like the markup around it',
      'one\n</div>\nthree\n',
      'one\n</div><div data-line="9" data-line-type="change-addition">&lt;b&gt; &amp; </script>\nthree\n',
      `--- a/${path}\n+++ b/${path}\n@@ -1,3 +1,3 @@\n one\n-</div>\n+</div><div data-line="9" data-line-type="change-addition">&lt;b&gt; &amp; </script>\n three\n`,
    ],
    ['an added file', '', 'const a = 1\nconst b = 2\n', `--- /dev/null\n+++ b/${path}\n@@ -0,0 +1,2 @@\n+const a = 1\n+const b = 2\n`],
    ['a deleted file', 'const a = 1\n', '', `--- a/${path}\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-const a = 1\n`],
    [
      'a missing final newline',
      'const a = 1\nconst b = 2',
      'const a = 1\nconst b = 3',
      `--- a/${path}\n+++ b/${path}\n@@ -1,2 +1,2 @@\n const a = 1\n-const b = 2\n\\ No newline at end of file\n+const b = 3\n\\ No newline at end of file\n`,
    ],
  ]
  for (const [name, oldText, newText, patch] of cases) {
    const fromText = await render({ budget, kind: 'diff', newText, oldText, path })
    const fromPatch = await render(patchInput(patch, oldText, newText, path, budget))
    assert.ok(fromText.kind === 'html', name)
    assert.deepEqual(fromText.plain?.rows, highlightedRows(fromText.html), name)
    assert.deepEqual(fromPatch, fromText, name)
  }
  assert.deepEqual(
    await render(patchInput(`--- a/${path}\n+++ b/${path}\n`, 'same\n', 'same\n', path, budget)),
    { kind: 'empty' },
  )
  assert.deepEqual(
    await render(patchInput(substitutionPatch(path, source, edited), source.join(''), edited.join(''), path, { ...budget, maxHunks: 1 })),
    { kind: 'omitted', reason: 'hunks' },
  )
  assert.deepEqual(
    await render(patchInput('--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n', 'a\n', 'a\n', path, budget)),
    { kind: 'error' },
  )
})

function highlightedRows(html: string) {
  const rows = html.slice(html.indexOf('<div data-content')).split(/(?=<div data-(?:line|no-newline|separator)[= ])/).slice(1)
  return rows.map((row) => {
    const type = /^[^>]*data-line-type="(?:change-)?(\w+)/.exec(row)?.[1]
    const line = /^<div data-line="(\d+)"/.exec(row)?.[1]
    return {
      kind: type ?? 'gap',
      line: line ? Number(line) : null,
      text: row.replace(/<[^>]*>/g, '').replace(/\n$/, '').replace(/&#x(\w+);/g, (_, code: string) => String.fromCodePoint(Number.parseInt(code, 16))),
    }
  })
}

function patchInput(
  patch: string,
  oldText: string,
  newText: string,
  path: string,
  budget: CodeRenderPatchInput['budget'],
): CodeRenderPatchInput {
  return {
    budget,
    kind: 'patch',
    newLines: codeTextMetrics(newText).lines,
    oldLines: codeTextMetrics(oldText).lines,
    patch,
    path,
  }
}

function substitutionPatch(path: string, before: string[], after: string[]) {
  const changed = before.flatMap((line, index) => line === after[index] ? [] : [index])
  const groups: number[][] = []
  for (const index of changed) {
    const group = groups.at(-1)
    if (group && index - (group.at(-1) ?? index) - 1 <= 8) group.push(index)
    else groups.push([index])
  }
  let patch = `--- a/${path}\n+++ b/${path}\n`
  for (const group of groups) {
    const start = Math.max((group[0] ?? 0) - 4, 0)
    const end = Math.min((group.at(-1) ?? 0) + 5, before.length)
    patch += `@@ -${start + 1},${end - start} +${start + 1},${end - start} @@\n`
    for (let index = start; index < end; index += 1) {
      patch += before[index] === after[index]
        ? ` ${before[index]}`
        : `-${before[index]}+${after[index]}`
    }
  }
  return patch
}
