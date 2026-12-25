import assert from 'node:assert/strict'
import test from 'node:test'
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
  setRequestAttachmentDraftText,
  subscribeRequestAttachmentDraft,
} from './request-attachment-drafts'
import '../../../lib/page-state-test-fixtures'

test.beforeEach(resetRequestAttachmentDraftManager)

test('drafts survive reopen and remain isolated by viewer, access, request, and target', () => {
  const base = {
    accessScope: 'maintainer-private',
    repoId: 'repo',
    requestId: 'request',
    target: 'discussion' as const,
    viewerId: 'ravi',
  }
  const key = requestAttachmentDraftKey(base)
  setRequestAttachmentDraftText(key, 'kept across route mounts')

  for (let i = 0; i < 20; i++) {
    const other = requestAttachmentDraftKey({ ...base, requestId: `other-${i}` })
    const leave = subscribeRequestAttachmentDraft(other, () => {})
    leave()
  }

  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base })).text, 'kept across route mounts')
  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base, viewerId: 'alex' })).text, '')
  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base, accessScope: 'public' })).text, '')
  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base, requestId: 'other' })).text, '')
  assert.equal(readRequestAttachmentDraft(requestAttachmentDraftKey({ ...base, target: 'reply:one' })).text, '')
})

test('an uploaded file keeps its stable markdown reference until the draft is cleared', () => {
  const key = 'draft'
  const [attachment] = addRequestAttachmentDraftFiles(
    key,
    [new File(['image'], 'screen.png', { type: 'image/png' })],
  )
  assert.ok(attachment)
  patchRequestAttachmentDraftFile(key, attachment.localId, {
    attachmentId: 'attachment / one',
    progress: 1,
    status: 'uploaded',
  })

  assert.equal(readRequestAttachmentDraft(key).attachments[0]?.attachmentId, 'attachment / one')
  assert.equal(requestAttachmentMarkdownReference('attachment / one'), '/request-attachments/attachment%20%2F%20one')

  clearRequestAttachmentDraft(key)
  assert.deepEqual(readRequestAttachmentDraft(key), { attachments: [], baseText: null, initialized: false, pending: false, submission: null, text: '' })
})

test('an access change clears only that repository draft and cancels its upload', () => {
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

