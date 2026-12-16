import type { RequestAttachmentLimitsResponse } from '@/api/types.generated'
import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { useRequestState } from '../detail/request-state-context'
import { Button } from '@/components/ui/button'
import { formatBytes } from '@/lib/format-bytes'
import { cn } from '@/lib/utils'
import { FileImage, FileVideo, Globe, LockKeyhole, Paperclip, RotateCcw, X } from 'lucide-react'
import {
  type ClipboardEvent,
  type DragEvent,
  type SubmitEvent,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react'
import {
  addRequestAttachmentDraftFiles,
  beginRequestAttachmentSubmission,
  requestAttachmentSubmissionPayload,
  clearRequestAttachmentDraft,
  finishRequestAttachmentSubmission,
  inferredMediaType,
  readRequestAttachmentDraft,
  requestAttachmentDraftKey,
  requestAttachmentMarkdownReference,
  resumesDraftAttachment,
  seedRequestAttachmentDraft,
  setRequestAttachmentDraftText,
  subscribeRequestAttachmentDraft,
  type DraftAttachment,
  type RequestAttachmentDraftTarget,
} from './request-attachment-drafts'
import { useRequestAttachments } from './request-attachment-context'
import { refreshRequestAttachments } from './request-attachment-resource'
import {
  attachmentTargetForDraft,
  removeUploadingRequestAttachment,
  uploadRequestAttachment,
} from './request-attachment-upload'
import {
  insertRequestAttachmentReferences,
  requestAttachmentDraftReference,
  requestAttachmentContentCount,
} from './request-attachment-reference'

const staleDescriptionMessage = 'The description changed while you were editing. Your draft is kept.'

export function RequestAttachmentEditor({
  autoFocus = false,
  enterSubmits = true,
  error = null,
  initialText = '',
  label,
  minHeight,
  onCancel,
  onCancelQuote,
  onSubmit,
  placeholder,
  quote,
  secondarySubmit,
  submissionSubject,
  submitIcon,
  submitLabel,
  suggestions,
  target,
}: {
  autoFocus?: boolean
  enterSubmits?: boolean
  error?: string | null
  initialText?: string
  label: string
  minHeight?: number
  onCancel?: () => void
  onCancelQuote?: () => void
  onSubmit: (markdown: string, baseText: string | null, submissionId: string) => Promise<boolean>
  placeholder: string
  quote?: { author: string; body: string; id: string } | null
  secondarySubmit?: {
    label: string
    onSubmit: (markdown: string, baseText: string | null, submissionId: string) => Promise<boolean>
  }
  submissionSubject?: string
  submitIcon?: ReactNode
  submitLabel: string
  suggestions?: string[]
  target: RequestAttachmentDraftTarget
}) {
  const environment = useRequestAttachments()
  const editorId = useId()
  const formId = `${editorId}-form`
  const fileInputRef = useRef<HTMLInputElement>(null)
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  const [pendingAction, setPendingAction] = useState<'primary' | 'secondary' | null>(null)
  const [dragging, setDragging] = useState(false)
  const [validationError, setValidationError] = useState<string | null>(null)
  const draftKey = requestAttachmentDraftKey({ ...environment, target })
  const subscribe = useCallback(
    (listener: () => void) => subscribeRequestAttachmentDraft(draftKey, listener),
    [draftKey],
  )
  const read = useCallback(() => readRequestAttachmentDraft(draftKey), [draftKey])
  const draft = useSyncExternalStore(subscribe, read, read)
  const pending = pendingAction !== null || draft.pending
  const sendingReply = pending && target.startsWith('reply:')
  const wasSendingReply = useRef(false)

  useEffect(() => {
    const restoring = wasSendingReply.current
    wasSendingReply.current = sendingReply
    if (!autoFocus || sendingReply || (restoring && document.activeElement !== document.body)) return
    const textarea = textareaRef.current
    textarea?.focus()
    if (target !== 'description') textarea?.form?.scrollIntoView({ block: 'nearest' })
  }, [autoFocus, target, quote?.id, sendingReply])
  const editsDescription = target === 'description'
  const staleDescription = editsDescription && draft.initialized && draft.baseText !== initialText
  const limits = environment.limits
  const acceptedMedia = limits
    ? [...limits.accepted_photo_media_types, ...limits.accepted_video_media_types]
    : []

  useEffect(() => {
    if (target !== 'discussion') seedRequestAttachmentDraft(draftKey, initialText)
  }, [draftKey, initialText, target])

  useFitToContent(textareaRef, draft.text)

  const readyAttachments = draft.attachments.filter(
    (attachment) => attachment.status === 'uploaded' && attachment.attachmentId,
  )
  const transfersReady = draft.attachments.every(
    (attachment) => attachment.status === 'uploaded',
  )
  const transferPending = draft.attachments.some(
    (attachment) => attachment.status !== 'uploaded',
  )
  const hasFailedTransfer = draft.attachments.some(
    (attachment) => attachment.status === 'failed',
  )
  const attachmentCount = requestAttachmentContentCount(draft.text, draft.attachments)
  const overLimit = limits !== null && attachmentCount > limits.max_attachments_per_content
  const canSubmit = !pending && !staleDescription && transfersReady && !overLimit && (
    editsDescription || Boolean(draft.text.trim()) || readyAttachments.length > 0
  )
  const status = editorStatus({
    hasFailedTransfer,
    overLimitBy: overLimit ? limits.max_attachments_per_content : null,
    transferPending,
  })
  const alert = validationError ?? error ?? (staleDescription ? staleDescriptionMessage : null)
  const draftChanged = staleDescription || draft.text !== initialText || draft.attachments.length > 0

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!canSubmit) return
    const action = event.nativeEvent.submitter?.dataset.submitAction === 'secondary'
      ? 'secondary'
      : 'primary'
    const submitAction = action === 'secondary'
      ? secondarySubmit?.onSubmit
      : onSubmit
    if (!submitAction) return
    const markdown = markdownWithAttachments(draft.text, readyAttachments)
    const submissionId = beginRequestAttachmentSubmission(
      draftKey,
      requestAttachmentSubmissionPayload({
        action,
        baseText: draft.baseText,
        markdown,
        quoteId: quote?.id ?? null,
        subject: submissionSubject ?? null,
      }),
    )
    if (!submissionId) return
    setPendingAction(action)
    let posted = false
    try {
      posted = await submitAction(markdown, draft.baseText, submissionId)
      if (posted) onCancelQuote?.()
    } finally {
      finishRequestAttachmentSubmission(submissionId, posted)
      setPendingAction(null)
    }
  }

  function addFiles(files: File[]) {
    if (readRequestAttachmentDraft(draftKey).pending) return
    if (!limits) {
      setValidationError(environment.attachmentsError ?? 'Attachment limits are still loading.')
      return
    }
    const resumableCount = draft.attachments.filter((attachment) =>
      files.some((file) => resumesDraftAttachment(attachment, file)),
    ).length
    const accepted = validateFiles(files, attachmentCount - resumableCount, limits)
    setValidationError(accepted.error)
    const attachments = addRequestAttachmentDraftFiles(draftKey, accepted.files)
    const unplaced = attachments.filter((attachment) =>
      !draft.text.includes(`](${requestAttachmentMarkdownReference(attachment.localId)})`),
    )
    if (unplaced.length > 0) {
      const textarea = textareaRef.current
      const cursor = textarea?.selectionStart ?? draft.text.length
      setRequestAttachmentDraftText(
        draftKey,
        insertRequestAttachmentReferences(
          draft.text,
          cursor,
          unplaced.map(requestAttachmentDraftReference),
        ),
      )
    }
    for (const attachment of attachments) upload(attachment.localId)
  }

  function upload(localId: string) {
    void uploadRequestAttachment({
      actions: environment.actions,
      draftKey,
      localId,
      params: environment.params,
      target: attachmentTargetForDraft(target),
      onCompleted: () => refreshRequestAttachments(environment.accessScope, environment.requestId),
    })
  }

  function handlePaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    const files: File[] = []
    for (const item of event.clipboardData.items) {
      if (item.kind !== 'file') continue
      const file = item.getAsFile()
      if (file) files.push(file)
    }
    if (files.length === 0) return
    event.preventDefault()
    addFiles(files)
  }

  function handleDrop(event: DragEvent<HTMLDivElement>) {
    event.preventDefault()
    setDragging(false)
    addFiles([...event.dataTransfer.files])
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (pending || event.nativeEvent.isComposing) return
    if (event.key === 'Escape') {
      event.preventDefault()
      if (quote && onCancelQuote) onCancelQuote()
      else if (onCancel) onCancel()
      else event.currentTarget.blur()
      return
    }
    if (event.key !== 'Enter' || event.shiftKey) return
    if (!enterSubmits && !event.metaKey && !event.ctrlKey) return
    event.preventDefault()
    event.currentTarget.form?.requestSubmit()
  }

  const attach = (
    <Button
      aria-label="Attach files"
      className={editsDescription ? undefined : 'absolute top-[7px] right-1.5 text-muted-foreground pointer-coarse:top-px pointer-coarse:right-px pointer-coarse:size-11'}
      disabled={!limits || pending}
      onClick={() => fileInputRef.current?.click()}
      size="icon-sm"
      title="Attach files. You can also drop or paste them."
      type="button"
      variant="ghost"
    >
      <Paperclip />
    </Button>
  )
  const actions = (
    <EditorActions
      canSubmit={canSubmit}
      formId={formId}
      attach={editsDescription ? attach : null}
      onCancel={onCancel}
      onDiscardDraft={editsDescription && draftChanged
        ? () => {
            clearRequestAttachmentDraft(draftKey)
            seedRequestAttachmentDraft(draftKey, initialText)
            setValidationError(null)
          }
        : undefined}
      pending={pending}
      pendingAction={pendingAction}
      secondarySubmit={secondarySubmit}
      status={status}
      submitIcon={submitIcon}
      submitLabel={submitLabel}
    />
  )

  return (
    <form
      className="min-w-0 scroll-my-4"
      hidden={sendingReply}
      id={formId}
      onSubmit={(event) => void submit(event)}
    >
      {suggestions && suggestions.length > 0 && !draft.text && (
        <div aria-label="Suggested replies" className="mb-3 flex flex-wrap gap-2" role="group">
          {suggestions.map(reply => (
            <Button
              disabled={pending}
              key={reply}
              onClick={() => {
                setRequestAttachmentDraftText(draftKey, reply)
                textareaRef.current?.focus()
              }}
              size="sm"
              type="button"
              variant="secondary"
            >
              {reply}
            </Button>
          ))}
        </div>
      )}
      <label className="sr-only" htmlFor={editorId}>{label}</label>
      {quote ? <QuotedReply disabled={pending} onCancel={onCancelQuote} quote={quote} /> : null}
      <div
        className={cn(
          'transition-colors',
          editsDescription
            ? '-mx-2 bg-muted/40 px-2 shadow-[inset_2px_0_0_var(--color-ring)]'
            : 'relative rounded-md border border-input bg-secondary focus-within:border-ring focus-within:bg-card',
          quote && 'rounded-t-none',
          dragging && 'ring-3 ring-ring/30',
        )}
        onDragEnter={(event) => { event.preventDefault(); setDragging(true) }}
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false)
        }}
        onDragOver={(event) => event.preventDefault()}
        onDrop={handleDrop}
      >
        <textarea
          className={cn(
            'block w-full resize-none bg-transparent outline-none placeholder:text-muted-foreground disabled:cursor-wait disabled:opacity-70',
            editsDescription ? 'text-base leading-[26px]' : 'py-3 pr-12 pl-3.5 text-base leading-[22px] pointer-fine:text-sm',
            target.startsWith('line-discussion:') && 'min-h-20',
          )}
          data-discussion-composer={target === 'discussion' || undefined}
          disabled={pending}
          id={editorId}
          onChange={(event) => setRequestAttachmentDraftText(draftKey, event.target.value)}
          onKeyDown={handleKeyDown}
          onPaste={handlePaste}
          placeholder={placeholder}
          ref={textareaRef}
          rows={1}
          style={minHeight === undefined ? undefined : { minHeight }}
          value={draft.text}
        />
        {!editsDescription && attach}
        {draft.attachments.length > 0 ? (
          <div className={cn('pb-2', !editsDescription && 'px-3')}>
            {draft.attachments.map((attachment) => (
              <DraftAttachmentRow
                attachment={attachment}
                disabled={pending}
                key={attachment.localId}
                onRemove={() => removeUploadingRequestAttachment(draftKey, attachment.localId)}
                onRetry={() => upload(attachment.localId)}
                onReselect={() => fileInputRef.current?.click()}
              />
            ))}
          </div>
        ) : null}
      </div>
      <input
        accept={acceptedMedia.join(',')}
        aria-label="Attach photos or videos"
        hidden
        disabled={pending}
        multiple
        onChange={(event) => {
          addFiles([...(event.target.files ?? [])])
          event.target.value = ''
        }}
        ref={fileInputRef}
        type="file"
      />
      {editsDescription && (
        <div className="flex flex-wrap gap-x-4 text-xs">
          {['What I tested', 'Not tested'].map((heading) => {
            const section = `## ${heading}`
            if (draft.text.split('\n').includes(section)) return null
            return (
              <button className="py-2 font-medium hover:underline" disabled={pending} key={heading} onClick={() => {
                const textarea = textareaRef.current
                if (!textarea) return
                const end = textarea.value.length
                textarea.setRangeText(`${end ? '\n\n' : ''}${section}\n\n`, end, end, 'end')
                setRequestAttachmentDraftText(draftKey, textarea.value)
                textarea.focus()
              }} type="button">+ {heading}</button>
            )
          })}
        </div>
      )}
      {alert ? <p className="mt-2 text-sm text-destructive" role="alert">{alert}</p> : null}
      {staleDescription ? <StaleDescriptionNotice currentDescription={initialText} /> : null}
      {target !== 'discussion' || draftChanged ? actions : null}
    </form>
  )
}

function EditorActions({
  canSubmit,
  formId,
  attach,
  onCancel,
  onDiscardDraft,
  pending,
  pendingAction,
  secondarySubmit,
  status,
  submitIcon,
  submitLabel,
}: {
  canSubmit: boolean
  formId: string
  attach: ReactNode
  onCancel?: () => void
  onDiscardDraft?: () => void
  pending: boolean
  pendingAction: 'primary' | 'secondary' | null
  secondarySubmit?: { label: string }
  status: string
  submitIcon?: ReactNode
  submitLabel: string
}) {
  return (
    <div className="mt-2 flex flex-wrap items-center gap-2">
      {attach ?? <DiscussionAudience />}
      {status && <p aria-live="polite" className="min-w-0 text-xs text-muted-foreground">{status}</p>}
      <div className="ml-auto flex min-w-0 flex-wrap items-center justify-end gap-2">
        {onDiscardDraft ? (
          <Button
            disabled={pending}
            onClick={onDiscardDraft}
            size="sm"
            title="Discard this draft and load the current description"
            type="button"
            variant="ghost"
          >
            Discard draft
          </Button>
        ) : null}
        {onCancel && (
          <Button
            className="px-2 text-[13px] text-muted-foreground"
            disabled={pending}
            onClick={onCancel}
            size="sm"
            type="button"
            variant="ghost"
          >
            Cancel
          </Button>
        )}
        {secondarySubmit ? (
          <Button
            className="px-2 text-[13px]"
            data-submit-action="secondary"
            disabled={!canSubmit}
            form={formId}
            size="sm"
            type="submit"
            variant="secondary"
          >
            {pendingAction === 'secondary' ? 'Saving…' : secondarySubmit.label}
          </Button>
        ) : null}
        <Button
          className="max-w-full text-[13px] whitespace-normal"
          disabled={!canSubmit}
          form={formId}
          size="sm"
          title={attach ? 'Ctrl+Enter or ⌘+Enter' : 'Enter to send, Shift+Enter for a new line'}
          type="submit"
          variant={attach ? 'default' : 'success'}
        >
          {submitIcon}
          {pendingAction === 'primary' ? 'Saving…' : submitLabel}
        </Button>
      </div>
    </div>
  )
}

function DiscussionAudience() {
  const { state } = useRequestState()
  const views = useRepoViews()
  const request = state?.detail.request
  if (!request) return null
  const draft = request.state === 'Draft'
  const Icon = !draft && request.view === views.anyone ? Globe : LockKeyhole
  return (
    <span className="inline-flex min-w-0 items-center gap-1 text-xs text-muted-foreground">
      <Icon className="size-3.5 shrink-0" />
      <span className="truncate">{draft ? 'Draft' : views.name(request.view)}</span>
    </span>
  )
}

function QuotedReply({
  disabled,
  onCancel,
  quote,
}: {
  disabled: boolean
  onCancel?: () => void
  quote: { author: string; body: string }
}) {
  return (
    <div className="@container flex min-w-0 items-center gap-2 rounded-t-md bg-muted px-3 py-1 text-xs text-muted-foreground">
      <span className="shrink-0">Replying to</span>
      <span className="min-w-0 truncate font-medium text-foreground @sm:max-w-[45%]">{quote.author}</span>
      <span className="hidden min-w-0 flex-1 truncate @sm:block">{quote.body}</span>
      <button aria-label="Cancel quoted reply" className="ml-auto shrink-0 p-1 hover:text-foreground pointer-coarse:p-2" disabled={disabled} onClick={onCancel} type="button">
        <X className="size-3.5" />
      </button>
    </div>
  )
}

function StaleDescriptionNotice({ currentDescription }: { currentDescription: string }) {
  return (
    <details className="mt-2 text-sm">
      <summary className="cursor-pointer">Current description</summary>
      <pre className="mt-2 whitespace-pre-wrap break-words font-sans">
        {currentDescription || 'No description.'}
      </pre>
    </details>
  )
}

function DraftAttachmentRow({
  attachment,
  disabled,
  onRemove,
  onReselect,
  onRetry,
}: {
  attachment: DraftAttachment
  disabled: boolean
  onRemove: () => void
  onReselect: () => void
  onRetry: () => void
}) {
  const mediaLabel = attachment.contentType.startsWith('video/') ? 'Video' : 'Photo'
  return (
    <div className="grid grid-cols-[2rem_minmax(0,1fr)_auto] items-center gap-2 border-t border-border py-2 first:border-t-0">
      {attachment.previewUrl ? (
        <img alt="" className="size-8 rounded object-cover" src={attachment.previewUrl} />
      ) : attachment.contentType.startsWith('video/') ? (
        <FileVideo aria-hidden="true" className="size-5 text-muted-foreground" />
      ) : (
        <FileImage aria-hidden="true" className="size-5 text-muted-foreground" />
      )}
      <div className="min-w-0">
        <p className="truncate text-xs font-medium">{attachment.name}</p>
        <p className={cn('text-xs text-muted-foreground', attachment.status === 'failed' && 'text-destructive')}>
          {attachment.status === 'failed'
            ? attachment.error
            : attachment.status === 'uploaded'
              ? `${mediaLabel} uploaded · preparing preview`
              : `${formatBytes(attachment.size)} · ${Math.round(attachment.progress * 100)}%`}
        </p>
        {attachment.status === 'uploading' ? (
          <progress
            aria-label={`${attachment.name}: ${Math.round(attachment.progress * 100)}% uploaded`}
            className="mt-1 block h-1 w-full max-w-60 appearance-none overflow-hidden rounded-full bg-muted [&::-moz-progress-bar]:bg-foreground [&::-webkit-progress-bar]:bg-muted [&::-webkit-progress-value]:bg-foreground"
            max={1}
            value={attachment.progress}
          />
        ) : null}
      </div>
      <div className="flex items-center">
        {attachment.status === 'failed' ? (
          <Button
            disabled={disabled}
            aria-label={attachment.file ? `Retry ${attachment.name}` : `Select ${attachment.name} again`}
            onClick={attachment.file ? onRetry : onReselect}
            size="icon-sm"
            title={attachment.file ? 'Retry upload' : 'Select the same file to resume'}
            type="button"
            variant="ghost"
          ><RotateCcw /></Button>
        ) : null}
        <Button disabled={disabled} aria-label={`Remove ${attachment.name}`} onClick={onRemove} size="icon-sm" title="Remove attachment" type="button" variant="ghost"><X /></Button>
      </div>
    </div>
  )
}

function useFitToContent(ref: RefObject<HTMLTextAreaElement | null>, text: string) {
  useLayoutEffect(() => {
    if (ref.current) fitToContent(ref.current)
  }, [ref, text])
  useEffect(() => {
    const textarea = ref.current
    if (!textarea) return
    let width = textarea.clientWidth
    const observer = new ResizeObserver(() => {
      if (textarea.clientWidth === width) return
      width = textarea.clientWidth
      fitToContent(textarea)
    })
    observer.observe(textarea)
    return () => observer.disconnect()
  }, [ref])
}

function fitToContent(textarea: HTMLTextAreaElement) {
  textarea.style.height = 'auto'
  textarea.style.height = `${textarea.scrollHeight}px`
}

function editorStatus({
  hasFailedTransfer,
  overLimitBy,
  transferPending,
}: {
  hasFailedTransfer: boolean
  overLimitBy: number | null
  transferPending: boolean
}) {
  if (overLimitBy !== null) return `You can attach up to ${overLimitBy} files here.`
  if (hasFailedTransfer) return 'Remove or retry failed files before saving.'
  if (transferPending) return 'Uploading files…'
  return ''
}

function markdownWithAttachments(text: string, attachments: DraftAttachment[]) {
  const trimmed = text.trim()
  const references = attachments.flatMap((attachment) => {
    if (!attachment.attachmentId) return []
    const path = requestAttachmentMarkdownReference(attachment.attachmentId)
    if (trimmed.includes(`](${path})`)) return []
    return [requestAttachmentDraftReference({
      contentType: attachment.contentType,
      localId: attachment.attachmentId,
      name: attachment.name,
    })]
  })
  return [trimmed, ...references].filter(Boolean).join('\n\n')
}

function validateFiles(
  files: File[],
  currentCount: number,
  limits: RequestAttachmentLimitsResponse,
) {
  const available = Math.max(0, limits.max_attachments_per_content - currentCount)
  const accepted: File[] = []
  let error: string | null = files.length > available
    ? `You can attach up to ${limits.max_attachments_per_content} files here.`
    : null
  const photoTypes = new Set(limits.accepted_photo_media_types)
  const videoTypes = new Set(limits.accepted_video_media_types)
  for (const file of files.slice(0, available)) {
    const mediaType = inferredMediaType(file)
    const isPhoto = photoTypes.has(mediaType)
    const isVideo = videoTypes.has(mediaType)
    if (!isPhoto && !isVideo) {
      error = `${file.name} is not a supported photo or video.`
      continue
    }
    const maxBytes = isVideo ? limits.max_video_bytes : limits.max_photo_bytes
    if (file.size > maxBytes) {
      error = `${file.name} is larger than the ${formatBytes(maxBytes)} limit.`
      continue
    }
    accepted.push(file)
  }
  return { error, files: accepted }
}
