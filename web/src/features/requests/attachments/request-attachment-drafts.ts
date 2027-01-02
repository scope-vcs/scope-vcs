import { perPage } from '../../../lib/page-state'
import { browserSessionStorage } from '../../../lib/session-storage'

export type RequestAttachmentDraftTarget =
  | 'description'
  | 'discussion'
  | `line-discussion:${string}`
  | `reply:${string}`

type RequestAttachmentDraftScope = {
  accessScope: string
  repoId: string
  requestId: string
  target: RequestAttachmentDraftTarget
  viewerId: string
}

type DraftAttachmentStatus =
  | 'queued'
  | 'uploading'
  | 'uploaded'
  | 'failed'

export type DraftAttachment = {
  attachmentId: string | null
  contentType: string
  error: string | null
  file: File | null
  localId: string
  name: string
  operationId: string
  previewUrl: string | null
  progress: number
  sha256: string | null
  size: number
  status: DraftAttachmentStatus
}

type RequestAttachmentDraft = {
  attachments: DraftAttachment[]
  baseText: string | null
  initialized: boolean
  pending: boolean
  submission: { id: string; payload: string } | null
  text: string
}

type Entry = {
  draft: RequestAttachmentDraft
  listeners: Set<() => void>
  touchedAt: number
}

const MAX_DRAFTS = 16
const MAX_RETAINED_FILE_BYTES = 1024 * 1024 * 1024
const STORAGE_PREFIX = 'scope.request-attachment-draft.'
const UNNAMED_ATTACHMENT_NAME = 'Pasted image'
const entries = perPage(() => new Map<string, Entry>())
const submissions = perPage(() => new Map<string, Promise<boolean>>())
let cancelUploadsForDraft: (key: string) => void = () => {}

export function requestAttachmentDraftKey(scope: RequestAttachmentDraftScope) {
  return JSON.stringify([
    scope.viewerId,
    scope.repoId,
    scope.requestId,
    scope.accessScope,
    scope.target,
  ])
}

export function readRequestAttachmentDraft(key: string) {
  return entryFor(key).draft
}

export function subscribeRequestAttachmentDraft(
  key: string,
  listener: () => void,
) {
  const entry = entryFor(key)
  entry.listeners.add(listener)
  return () => {
    entry.listeners.delete(listener)
    if (entry.listeners.size > 0 || entries().get(key) !== entry) return
    if (!needsRecovery(entry.draft)) entries().delete(key)
    else evictIdleDrafts()
  }
}

function needsRecovery(draft: RequestAttachmentDraft) {
  return draft.text !== (draft.baseText ?? '') || draft.attachments.length > 0 ||
    draft.pending || draft.submission !== null
}

export function setRequestAttachmentDraftText(key: string, text: string) {
  if (entryFor(key).draft.pending) return
  update(key, (draft) => draft.text === text && draft.initialized
    ? draft
    : { ...draft, initialized: true, submission: null, text })
}

export function seedRequestAttachmentDraft(key: string, text: string) {
  update(key, (draft) => draft.initialized
    ? draft
    : { ...draft, baseText: text, initialized: true, text })
}

export function replaceRequestAttachmentDraftReference(
  key: string,
  localId: string,
  attachmentId: string,
) {
  const localPath = requestAttachmentMarkdownReference(localId)
  const finalPath = requestAttachmentMarkdownReference(attachmentId)
  update(key, (draft) => ({
    ...draft,
    text: draft.text.replaceAll(`](${localPath})`, `](${finalPath})`),
  }))
}

function draftAttachmentName(file: File) {
  return file.name || UNNAMED_ATTACHMENT_NAME
}

export function resumesDraftAttachment(attachment: DraftAttachment, file: File) {
  return attachment.file === null && attachment.attachmentId === null &&
    attachment.name === draftAttachmentName(file) &&
    attachment.size === file.size
}

export function addRequestAttachmentDraftFiles(key: string, files: File[]) {
  if (files.length === 0 || entryFor(key).draft.pending) return []
  const entry = entryFor(key)
  const additions: DraftAttachment[] = []
  let attachments = [...entry.draft.attachments]
  for (const file of files) {
    const resumableIndex = attachments.findIndex((attachment) => resumesDraftAttachment(attachment, file))
    if (resumableIndex >= 0) {
      const resumable = attachments[resumableIndex]
      if (!resumable) continue
      const resumed: DraftAttachment = {
        ...resumable,
        contentType: inferredMediaType(file),
        error: null,
        file,
        previewUrl: createPreviewUrl(file),
        progress: 0,
        status: 'queued',
      }
      attachments[resumableIndex] = resumed
      additions.push(resumed)
      continue
    }
    const addition: DraftAttachment = {
      attachmentId: null,
      contentType: inferredMediaType(file),
      error: null,
      file,
      localId: crypto.randomUUID(),
      name: draftAttachmentName(file),
      operationId: crypto.randomUUID(),
      previewUrl: createPreviewUrl(file),
      progress: 0,
      sha256: null,
      size: file.size,
      status: 'queued',
    }
    attachments.push(addition)
    additions.push(addition)
  }
  update(key, (draft) => ({
    ...draft,
    attachments,
    submission: null,
  }))
  evictIdleDrafts()
  return additions
}

export function patchRequestAttachmentDraftFile(
  key: string,
  localId: string,
  patch: Partial<Omit<DraftAttachment, 'file' | 'localId'>>,
) {
  update(key, (draft) => ({
    ...draft,
    attachments: draft.attachments.map((attachment) =>
      attachment.localId === localId
        ? { ...attachment, ...patch }
        : attachment,
    ),
  }))
}

export function removeRequestAttachmentDraftFile(key: string, localId: string) {
  if (entryFor(key).draft.pending) return
  const removed = entryFor(key).draft.attachments.find(
    (attachment) => attachment.localId === localId,
  )
  revokePreviewUrl(removed?.previewUrl)
  update(key, (draft) => ({
    ...draft,
    submission: null,
    attachments: draft.attachments.filter(
      (attachment) => attachment.localId !== localId,
    ),
    text: removeReference(
      removeReference(draft.text, localId),
      removed?.attachmentId ?? localId,
    ),
  }))
}

function removeReference(text: string, attachmentId: string) {
  const path = requestAttachmentMarkdownReference(attachmentId)
    .replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  return text
    .replace(new RegExp(`!?\\[[^\\]]*\\]\\(${path}\\)`, 'g'), '')
    .replace(/\n{3,}/g, '\n\n')
    .trim()
}

export function clearRequestAttachmentDraft(key: string) {
  cancelUploadsForDraft(key)
  for (const attachment of entryFor(key).draft.attachments) {
    revokePreviewUrl(attachment.previewUrl)
  }
  update(key, () => emptyDraft())
}

export function resetRequestAttachmentDraftManager() {
  for (const entry of entries().values()) {
    for (const attachment of entry.draft.attachments) {
      revokePreviewUrl(attachment.previewUrl)
    }
  }
  entries().clear()
}

export function registerRequestAttachmentDraftUploadCanceller(
  cancel: (key: string) => void,
) {
  cancelUploadsForDraft = cancel
}

export function activateRequestAttachmentDraftScope({
  accessScope,
  repoId,
  viewerId,
}: Pick<RequestAttachmentDraftScope, 'accessScope' | 'repoId' | 'viewerId'>) {
  for (const key of knownDraftKeys()) {
    const parsed = parseDraftKey(key)
    if (!parsed) continue
    const outsideViewer = parsed.viewerId !== viewerId
    const changedRepoAccess = parsed.repoId === repoId && parsed.accessScope !== accessScope
    if (outsideViewer || changedRepoAccess) discardDraftKey(key)
  }
}

export function activateRequestAttachmentDraftViewer(viewerId: string) {
  for (const key of knownDraftKeys()) {
    const parsed = parseDraftKey(key)
    if (parsed && parsed.viewerId !== viewerId) discardDraftKey(key)
  }
}

function knownDraftKeys() {
  const keys = new Set(entries().keys())
  const storage = browserSessionStorage()
  if (storage) {
    try {
      for (let index = 0; index < storage.length; index += 1) {
        const storageKey = storage.key(index)
        if (storageKey?.startsWith(STORAGE_PREFIX)) keys.add(storageKey.slice(STORAGE_PREFIX.length))
      }
    } catch {}
  }
  return keys
}

function releaseDraft(key: string) {
  cancelUploadsForDraft(key)
  const entry = entries().get(key)
  for (const attachment of entry?.draft.attachments ?? []) revokePreviewUrl(attachment.previewUrl)
  entries().delete(key)
}

function discardDraftKey(key: string) {
  releaseDraft(key)
  try {
    browserSessionStorage()?.removeItem(`${STORAGE_PREFIX}${key}`)
  } catch {}
}

export function requestAttachmentMarkdownReference(attachmentId: string) {
  return `/request-attachments/${encodeURIComponent(attachmentId)}`
}

function entryFor(key: string) {
  const current = entries().get(key)
  if (current) {
    current.touchedAt = Date.now()
    return current
  }
  const created: Entry = {
    draft: restore(key),
    listeners: new Set(),
    touchedAt: Date.now(),
  }
  entries().set(key, created)
  evictIdleDrafts(created)
  return created
}

function update(
  key: string,
  updater: (draft: RequestAttachmentDraft) => RequestAttachmentDraft,
) {
  const entry = entryFor(key)
  const next = updater(entry.draft)
  if (next === entry.draft) return
  entry.draft = next
  entry.touchedAt = Date.now()
  for (const listener of entry.listeners) listener()
  persist(key, next)
}

function evictIdleDrafts(keep?: Entry) {
  const retainedBytes = () => [...entries().values()].reduce(
    (total, entry) => total + entry.draft.attachments.reduce(
      (draftTotal, attachment) => draftTotal + (attachment.file?.size ?? 0),
      0,
    ),
    0,
  )
  if (entries().size <= MAX_DRAFTS && retainedBytes() <= MAX_RETAINED_FILE_BYTES) return
  const candidates = [...entries()]
    .filter(([, entry]) =>
      entry !== keep &&
      entry.listeners.size === 0 &&
      !entry.draft.pending &&
      !entry.draft.attachments.some(({ status }) => status === 'uploading'),
    )
    .sort((left, right) => left[1].touchedAt - right[1].touchedAt)
  for (const [key] of candidates) {
    if (entries().size <= MAX_DRAFTS && retainedBytes() <= MAX_RETAINED_FILE_BYTES) break
    releaseDraft(key)
  }
}

function emptyDraft(): RequestAttachmentDraft {
  return { attachments: [], baseText: null, initialized: false, pending: false, submission: null, text: '' }
}

function isDraftKeyParts(value: unknown): value is [string, string, string, string, string] {
  return Array.isArray(value) && value.length === 5 && value.every((part: unknown) => typeof part === 'string')
}

function parseDraftKey(key: string) {
  try {
    const parts: unknown = JSON.parse(key)
    if (!isDraftKeyParts(parts)) return null
    const [viewerId, repoId, , accessScope] = parts
    return { accessScope, repoId, viewerId }
  } catch {
    return null
  }
}

const MEDIA_TYPES_BY_EXTENSION: Record<string, string> = {
  gif: 'image/gif',
  heic: 'image/heic',
  heif: 'image/heif',
  jpeg: 'image/jpeg',
  jpg: 'image/jpeg',
  mov: 'video/quicktime',
  mp4: 'video/mp4',
  png: 'image/png',
  webm: 'video/webm',
  webp: 'image/webp',
}

export function inferredMediaType(file: File) {
  if (file.type) return file.type
  const extension = file.name.split('.').at(-1)?.toLowerCase() ?? ''
  return MEDIA_TYPES_BY_EXTENSION[extension] ?? 'application/octet-stream'
}

function persist(key: string, draft: RequestAttachmentDraft) {
  const storage = browserSessionStorage()
  if (!storage) return
  try {
    if (!needsRecovery(draft)) {
      storage.removeItem(`${STORAGE_PREFIX}${key}`)
      return
    }
    storage.setItem(`${STORAGE_PREFIX}${key}`, JSON.stringify({
      attachments: draft.attachments.map((attachment) => ({
        attachmentId: attachment.attachmentId,
        contentType: attachment.contentType,
        localId: attachment.localId,
        name: attachment.name,
        operationId: attachment.operationId,
        sha256: attachment.sha256,
        size: attachment.size,
      })),
      baseText: draft.baseText,
      initialized: draft.initialized,
      submission: draft.submission,
      text: draft.text,
    }))
  } catch {}
}

function restore(key: string): RequestAttachmentDraft {
  const storage = browserSessionStorage()
  if (!storage) return emptyDraft()
  try {
    const raw = storage.getItem(`${STORAGE_PREFIX}${key}`)
    if (!raw) return emptyDraft()
    const value: unknown = JSON.parse(raw)
    if (!value || typeof value !== 'object') return emptyDraft()
    const record = value as { attachments?: unknown; baseText?: unknown; initialized?: unknown; submission?: unknown; text?: unknown }
    const attachments = Array.isArray(record.attachments)
      ? record.attachments.flatMap((item): DraftAttachment[] => {
          if (!item || typeof item !== 'object') return []
          const attachment = item as Record<string, unknown>
          if (
            typeof attachment.localId !== 'string' ||
            typeof attachment.name !== 'string' ||
            typeof attachment.operationId !== 'string' ||
            typeof attachment.size !== 'number' ||
            typeof attachment.contentType !== 'string'
          ) return []
          const attachmentId = typeof attachment.attachmentId === 'string'
            ? attachment.attachmentId
            : null
          return [{
            attachmentId,
            contentType: attachment.contentType,
            error: attachmentId ? null : 'Select the same file to resume this upload.',
            file: null,
            localId: attachment.localId,
            name: attachment.name,
            operationId: attachment.operationId,
            previewUrl: null,
            progress: attachmentId ? 1 : 0,
            sha256: typeof attachment.sha256 === 'string' ? attachment.sha256 : null,
            size: attachment.size,
            status: attachmentId ? 'uploaded' : 'failed',
          }]
        })
      : []
    return {
      attachments,
      baseText: typeof record.baseText === 'string' ? record.baseText : null,
      initialized: record.initialized === true,
      pending: false,
      submission: restoredSubmission(record.submission),
      text: typeof record.text === 'string' ? record.text : '',
    }
  } catch {
    return emptyDraft()
  }
}

function createPreviewUrl(file: File) {
  return ['image/png', 'image/jpeg', 'image/webp', 'image/gif'].includes(inferredMediaType(file)) &&
    typeof URL.createObjectURL === 'function'
    ? URL.createObjectURL(file)
    : null
}

function revokePreviewUrl(url: string | null | undefined) {
  if (url && typeof URL.revokeObjectURL === 'function') URL.revokeObjectURL(url)
}

function restoredSubmission(value: unknown): RequestAttachmentDraft['submission'] {
  if (!value || typeof value !== 'object' || !('id' in value) || !('payload' in value)) return null
  return typeof value.id === 'string' && typeof value.payload === 'string'
    ? { id: value.id, payload: value.payload } : null
}

export function requestAttachmentSubmissionPayload({
  action,
  baseText,
  markdown,
  quoteId,
  subject,
}: {
  action: 'primary' | 'secondary'
  baseText: string | null
  markdown: string
  quoteId: string | null
  subject: string | null
}) {
  return JSON.stringify([action, markdown, baseText, quoteId, subject])
}

export function beginRequestAttachmentSubmission(key: string, payload: string) {
  const draft = entryFor(key).draft
  if (draft.pending) return null
  const submission = draft.submission?.payload === payload
    ? draft.submission : { id: crypto.randomUUID(), payload }
  update(key, (current) => ({ ...current, pending: true, submission }))
  return submission.id
}

export function finishRequestAttachmentSubmission(id: string, posted: boolean) {
  for (const [key, entry] of entries()) {
    if (entry.draft.submission?.id !== id) continue
    if (posted) clearRequestAttachmentDraft(key)
    else update(key, (draft) => ({ ...draft, pending: false }))
  }
}

export function runRequestContentSubmission(id: string, send: () => Promise<boolean>) {
  const active = submissions().get(id)
  if (active) return active
  for (const [key, entry] of entries()) {
    if (entry.draft.submission?.id === id) {
      update(key, (draft) => ({ ...draft, pending: true }))
    }
  }
  const operation = Promise.resolve().then(send).then((posted) => {
    finishRequestAttachmentSubmission(id, posted)
    return posted
  }, (error: unknown) => {
    finishRequestAttachmentSubmission(id, false)
    throw error
  }).finally(() => submissions().delete(id))
  submissions().set(id, operation)
  return operation
}
