import assert from 'node:assert/strict'
import test from 'node:test'
import { resetViewerState } from '../../lib/viewer-state'
import { loadPreparedRepoFile, type RepoFileLoadResult } from './repo-code-route-data'
import { repoFileCacheKey, repoFileResource } from './repo-file-cache'
import type { RepoFile } from './repo-file-highlight'

function plainFile(overrides: Partial<RepoFile> = {}): RepoFile {
  return {
    content: { kind: 'text', text: 'export const answer = 42\n' },
    highlightedHtml: null,
    label: 'public',
    oid: 'oid-1',
    path: 'src/answer.ts',
    size_bytes: 25,
    ...overrides,
  }
}

function fileIdentity(path = 'src/answer.ts') {
  return repoFileCacheKey({
    contentVersion: 1,
    path,
    repoId: 'repo-1',
    scope: 'viewer-a',
    version: { kind: 'main' },
    view: 'public',
  })
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((nextResolve, nextReject) => {
    resolve = nextResolve
    reject = nextReject
  })
  return { promise, reject, resolve }
}

function flushMicrotasks() {
  return new Promise<void>((resolve) => setImmediate(resolve))
}

test('applies immediately settled and delayed highlights without extra requests', async () => {
  repoFileResource.clear()
  const immediateId = fileIdentity('src/immediate.ts')
  let immediateRequests = 0
  const loadImmediate = (signal: AbortSignal) =>
    loadPreparedRepoFile({
      identity: immediateId,
      load: async (): Promise<RepoFileLoadResult> => {
        immediateRequests += 1
        return {
          file: plainFile({ oid: 'oid-immediate', path: 'src/immediate.ts' }),
          pendingHighlight: Promise.resolve('<pre>immediate</pre>'),
          status: 'ready',
        }
      },
      signal,
      version: '',
    })

  await repoFileResource.ensure(immediateId, '', loadImmediate)
  await flushMicrotasks()
  assert.equal(repoFileResource.getSnapshot(immediateId).value?.highlightedHtml, '<pre>immediate</pre>')
  await repoFileResource.ensure(immediateId, '', loadImmediate)
  assert.equal(immediateRequests, 1)

  const delayedId = fileIdentity('src/delayed.ts')
  const pendingHighlight = deferred<string | null>()
  let delayedRequests = 0
  const loadDelayed = (signal: AbortSignal) =>
    loadPreparedRepoFile({
      identity: delayedId,
      load: async (): Promise<RepoFileLoadResult> => {
        delayedRequests += 1
        return {
          file: plainFile({ oid: 'oid-delayed', path: 'src/delayed.ts' }),
          pendingHighlight: pendingHighlight.promise,
          status: 'ready',
        }
      },
      signal,
      version: '',
    })

  const loaded = await repoFileResource.ensure(delayedId, '', loadDelayed)
  assert.equal(loaded?.content.kind, 'text')
  assert.equal(repoFileResource.getSnapshot(delayedId).value?.highlightedHtml, null)

  let updates = 0
  const unsubscribe = repoFileResource.subscribe(delayedId, () => {
    updates += 1
  })
  pendingHighlight.resolve('<pre>delayed</pre>')
  await flushMicrotasks()
  unsubscribe()

  assert.equal(updates, 1)
  assert.equal(repoFileResource.getSnapshot(delayedId).value?.highlightedHtml, '<pre>delayed</pre>')
  await repoFileResource.ensure(delayedId, '', loadDelayed)
  assert.equal(delayedRequests, 1)
})

test('keeps plain text when delayed highlight resolves null or rejects', async () => {
  repoFileResource.clear()
  for (const [path, settle] of [
    ['src/null.ts', (d: ReturnType<typeof deferred<string | null>>) => d.resolve(null)],
    ['src/rejected.ts', (d: ReturnType<typeof deferred<string | null>>) => d.reject(new Error('stream closed'))],
  ] as const) {
    const identity = fileIdentity(path)
    const pending = deferred<string | null>()
    await repoFileResource.ensure(identity, '', (signal) =>
      loadPreparedRepoFile({
        identity,
        load: async () => ({
          file: plainFile({ path }),
          pendingHighlight: pending.promise,
          status: 'ready',
        }),
        signal,
        version: '',
      }),
    )
    settle(pending)
    await flushMicrotasks()
    assert.equal(repoFileResource.getSnapshot(identity).value?.highlightedHtml, null)
    assert.equal(repoFileResource.getSnapshot(identity).error, null)
  }
})

test('drops stale highlights across invalidation, reload, version changes, and viewer resets', async () => {
  repoFileResource.clear()
  const invalidatedId = fileIdentity('src/invalidated.ts')
  const firstHighlight = deferred<string | null>()
  const secondResponse = deferred<RepoFileLoadResult>()
  const secondHighlight = deferred<string | null>()

  await repoFileResource.ensure(invalidatedId, '', (signal) =>
    loadPreparedRepoFile({
      identity: invalidatedId,
      load: async () => ({
        file: plainFile({ oid: 'oid-v1', path: 'src/invalidated.ts' }),
        pendingHighlight: firstHighlight.promise,
        status: 'ready',
      }),
      signal,
      version: '',
    }),
  )

  repoFileResource.invalidate(invalidatedId)
  const reload = repoFileResource.ensure(invalidatedId, '', (signal) =>
    loadPreparedRepoFile({
      identity: invalidatedId,
      load: () => secondResponse.promise,
      signal,
      version: '',
    }),
  )
  await flushMicrotasks()

  firstHighlight.resolve('<pre>stale-v1</pre>')
  await flushMicrotasks()
  assert.equal(repoFileResource.getSnapshot(invalidatedId).pending, true)
  assert.equal(repoFileResource.getSnapshot(invalidatedId).value?.highlightedHtml, null)

  secondResponse.resolve({
    file: plainFile({ oid: 'oid-v2', path: 'src/invalidated.ts' }),
    pendingHighlight: secondHighlight.promise,
    status: 'ready',
  })
  await reload
  secondHighlight.resolve('<pre>fresh-v2</pre>')
  await flushMicrotasks()
  assert.equal(repoFileResource.getSnapshot(invalidatedId).value?.oid, 'oid-v2')
  assert.equal(repoFileResource.getSnapshot(invalidatedId).value?.highlightedHtml, '<pre>fresh-v2</pre>')

  const versionedId = fileIdentity('src/versioned.ts')
  const v1Highlight = deferred<string | null>()
  await repoFileResource.ensure(versionedId, '1', (signal) =>
    loadPreparedRepoFile({
      identity: versionedId,
      load: async () => ({
        file: plainFile({ oid: 'oid-1', path: 'src/versioned.ts' }),
        pendingHighlight: v1Highlight.promise,
        status: 'ready',
      }),
      signal,
      version: '1',
    }),
  )
  await repoFileResource.ensure(versionedId, '2', (signal) =>
    loadPreparedRepoFile({
      identity: versionedId,
      load: async () => ({
        file: plainFile({ oid: 'oid-2', path: 'src/versioned.ts' }),
        pendingHighlight: Promise.resolve('<pre>v2</pre>'),
        status: 'ready',
      }),
      signal,
      version: '2',
    }),
  )
  v1Highlight.resolve('<pre>stale-v1</pre>')
  await flushMicrotasks()
  assert.equal(repoFileResource.getSnapshot(versionedId).value?.oid, 'oid-2')
  assert.equal(repoFileResource.getSnapshot(versionedId).value?.highlightedHtml, '<pre>v2</pre>')

  const viewerId = fileIdentity('src/viewer.ts')
  const viewerHighlight = deferred<string | null>()
  await repoFileResource.ensure(viewerId, '', (signal) =>
    loadPreparedRepoFile({
      identity: viewerId,
      load: async () => ({
        file: plainFile({ oid: 'oid-viewer', path: 'src/viewer.ts' }),
        pendingHighlight: viewerHighlight.promise,
        status: 'ready',
      }),
      signal,
      version: '',
    }),
  )
  resetViewerState()
  viewerHighlight.resolve('<pre>previous-viewer</pre>')
  await flushMicrotasks()
  assert.equal(repoFileResource.getSnapshot(viewerId).value, null)
})
