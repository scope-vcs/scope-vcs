import assert from 'node:assert/strict'
import test, { type TestContext } from 'node:test'
import * as storage from '../../../lib/session-storage'
import {
  activateRequestAttachmentDraftScope,
  addRequestAttachmentDraftFiles,
  clearRequestAttachmentDraft,
  beginRequestAttachmentSubmission,
  runRequestContentSubmission,
  patchRequestAttachmentDraftFile,
  readRequestAttachmentDraft,
  requestAttachmentDraftKey,
  requestAttachmentMarkdownReference,
  registerRequestAttachmentDraftUploadCanceller,
  resetRequestAttachmentDraftManager,
  seedRequestAttachmentDraft,
  setRequestAttachmentDraftText,
  subscribeRequestAttachmentDraft,
} from './request-attachment-drafts'
import '../../../lib/page-state-test-fixtures'

test.beforeEach(resetRequestAttachmentDraftManager)

function useSessionStorage(t: TestContext) {
  t.mock.method(storage, 'browserSessionStorage', () => sessionStorage)
  t.after(() => sessionStorage.clear())
}

test('opening blank replies preserves unsent text even without session storage', () => {
  const base = {
    accessScope: 'maintainer-private',
    repoId: 'repo',
    requestId: 'request',
    target: 'reply:original' as const,
    viewerId: 'ravi',
  }
  const key = requestAttachmentDraftKey(base)
  seedRequestAttachmentDraft(key, '')
  setRequestAttachmentDraftText(key, 'kept across route mounts')

  for (let i = 0; i < 20; i++) {
    const other = requestAttachmentDraftKey({ ...base, target: `reply:${i}` })
    const leave = subscribeRequestAttachmentDraft(other, () => {})
    seedRequestAttachmentDraft(other, '')
    leave()
  }

  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base })).text, 'kept across route mounts')
  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base, viewerId: 'alex' })).text, '')
  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base, accessScope: 'public' })).text, '')
  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base, requestId: 'other' })).text, '')
  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base, target: 'reply:one' })).text, '')
})

test('a reload keeps a deliberate deletion but drops an untouched description', (t) => {
  useSessionStorage(t)
  seedRequestAttachmentDraft('description', 'First version')
  resetRequestAttachmentDraftManager()
  seedRequestAttachmentDraft('description', 'Published edit')
  setRequestAttachmentDraftText('description', '')
  resetRequestAttachmentDraftManager()
  seedRequestAttachmentDraft('description', 'Published edit')
  const draft = readRequestAttachmentDraft('description')
  assert.equal(draft.baseText, 'Published edit')
  assert.equal(draft.text, '')
})

test('a reply and its uploaded file survive eviction and reload until cleared', (t) => {
  useSessionStorage(t)
  const key = 'draft'
  setRequestAttachmentDraftText(key, 'See attached')
  const first = new File(['image'], 'screen.png', { type: 'image/png' })
  const next = new File(['other'], 'screen.png', { type: 'image/png' })
  const [attachment, interrupted] = addRequestAttachmentDraftFiles(key, [first, next])
  assert.ok(attachment && interrupted)
  patchRequestAttachmentDraftFile(key, attachment.localId, {
    attachmentId: 'attachment / one',
    progress: 1,
    status: 'uploaded',
  })

  for (let i = 0; i < 20; i++) setRequestAttachmentDraftText(`reply:${i}`, 'another draft')
  assert.equal(readRequestAttachmentDraft(key).attachments[0]?.file, null)
  resetRequestAttachmentDraftManager()
  assert.equal(readRequestAttachmentDraft(key).text, 'See attached')
  const [resumed] = addRequestAttachmentDraftFiles(key, [next])
  assert.equal(resumed?.operationId, interrupted.operationId)
  assert.equal(readRequestAttachmentDraft(key).attachments[0]?.attachmentId, 'attachment / one')
  assert.equal(requestAttachmentMarkdownReference('attachment / one'), '/request-attachments/attachment%20%2F%20one')

  clearRequestAttachmentDraft(key)
  resetRequestAttachmentDraftManager()
  assert.deepEqual(readRequestAttachmentDraft(key), { attachments: [], baseText: null, initialized: false, pending: false, submission: null, text: '' })
})

test('an access change clears only that repository draft and cancels its upload', (t) => {
  useSessionStorage(t)
  const oldScope = {
    accessScope: 'old-private', repoId: 'repo-one', requestId: 'request', target: 'discussion' as const, viewerId: 'viewer',
  }
  const otherScope = { ...oldScope, accessScope: 'other-private', repoId: 'repo-two' }
  const oldKey = requestAttachmentDraftKey(oldScope)
  const otherKey = requestAttachmentDraftKey(otherScope)
  setRequestAttachmentDraftText(oldKey, 'restricted draft')
  setRequestAttachmentDraftText(otherKey, 'other repository draft')
  const canceled: string[] = []
  registerRequestAttachmentDraftUploadCanceller((key) => canceled.push(key))

  try {
    activateRequestAttachmentDraftScope({
      accessScope: 'new-public',
      repoId: 'repo-one',
      viewerId: 'viewer',
    })

    assert.deepEqual(canceled, [oldKey])
    assert.equal(readRequestAttachmentDraft(oldKey).text, '')
    resetRequestAttachmentDraftManager()
    assert.equal(readRequestAttachmentDraft(oldKey).text, '')
    assert.equal(readRequestAttachmentDraft(otherKey).text, 'other repository draft')
  } finally {
    registerRequestAttachmentDraftUploadCanceller(() => {})
  }
})

test('composer retries and failed-row retries send one operation and clear the same draft', async () => {
  setRequestAttachmentDraftText('discussion', 'one discussion')
  const id = beginRequestAttachmentSubmission('discussion', 'same immutable payload')!
  let calls = 0
  assert.equal(await runRequestContentSubmission(id, async () => { calls += 1; return false }), false)
  assert.equal(beginRequestAttachmentSubmission('discussion', 'same immutable payload'), id)
  let complete!: (posted: boolean) => void
  const send = () => { calls += 1; return new Promise<boolean>((resolve) => { complete = resolve }) }
  const composerRetry = runRequestContentSubmission(id, send)
  const rowRetry = runRequestContentSubmission(id, send)
  assert.equal(composerRetry, rowRetry)
  await Promise.resolve()
  complete(true)
  assert.equal(await rowRetry, true)
  assert.equal(calls, 2)
  assert.equal(readRequestAttachmentDraft('discussion').text, '')
})

