import type { RequestAttachmentDraftTarget } from '../attachments/request-attachment-drafts'
import { RequestAttachmentEditor } from '../attachments/request-attachment-editor'

export function RequestDiscussionComposer({
  onSubmit,
}: {
  onSubmit: (body: string, submissionId: string) => Promise<boolean>
}) {
  return (
    <RequestAttachmentEditor
      label="Start a new discussion"
      onSubmit={(body, _base, submissionId) => onSubmit(body, submissionId)}
      placeholder="Start a new discussion…"
      submitLabel="Start discussion"
      target="discussion"
    />
  )
}

export function RequestLineDiscussionComposer({
  error,
  label,
  onCancel,
  onSubmit,
  subject,
  target,
}: {
  error: string | null
  label: string
  onCancel: () => void
  onSubmit: (body: string, submissionId: string) => Promise<boolean>
  subject: string
  target: RequestAttachmentDraftTarget
}) {
  return (
    <RequestAttachmentEditor
      autoFocus
      error={error}
      label={`Start a discussion on ${label}`}
      onCancel={onCancel}
      onSubmit={(body, _base, submissionId) => onSubmit(body, submissionId)}
      placeholder={`Discuss ${label}…`}
      submitLabel="Start discussion"
      submissionSubject={subject}
      target={target}
    />
  )
}

export function RequestReplyComposer({
  discussionId,
  recipient,
  onCancel,
  onCancelQuote,
  onSubmit,
  quote,
  reopen,
  waitAfterReply,
}: {
  discussionId: string
  recipient: string
  onCancel: () => void
  onCancelQuote: () => void
  onSubmit: (body: string, submissionId: string) => Promise<boolean>
  quote: { author: string; body: string; id: string } | null
  reopen: boolean
  waitAfterReply?: (body: string, submissionId: string) => Promise<boolean>
}) {
  return (
    <RequestAttachmentEditor
      autoFocus
      label={reopen ? 'Reopen and reply' : 'Reply'}
      onCancel={onCancel}
      onSubmit={(body, _base, submissionId) => onSubmit(body, submissionId)}
      placeholder={
        reopen
          ? 'Explain why this discussion needs to continue…'
          : quote ? 'Write a reply…' : `Reply to ${recipient}…`
      }
      quote={quote}
      onCancelQuote={onCancelQuote}
      secondarySubmit={waitAfterReply ? {
        label: 'Reply & wait',
        onSubmit: (body, _base, submissionId) => waitAfterReply(body, submissionId),
      } : undefined}
      submitLabel={reopen ? 'Reopen and reply' : 'Reply'}
      target={`reply:${discussionId}`}
    />
  )
}
