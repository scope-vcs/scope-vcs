import type {
  RequestActorSummaryResponse,
  RequestAuthorRecordResponse,
  RequestCheckTriageResponse,
  RequestDiffStatResponse,
} from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import {
  abbreviatedCount,
  diffStatFilesLabel,
  diffStatHasLines,
  diffStatLabel,
  diffStatWithChanges,
} from '@/lib/diff-stat'
import * as Dialog from '@radix-ui/react-dialog'
import { LoaderCircle } from 'lucide-react'
import type { SubmitEvent } from 'react'
import { actorHandle } from '../detail/request-actor'
import { authorRecordSummary } from '../detail/request-author-record-model'
import {
  requestChecksBuildScriptWarning,
  requestChecksWorkflowWarning,
  requestPublicChecksNote,
} from '../detail/request-labels'

export type RequestCiApprovalTriage = Pick<
  RequestCheckTriageResponse,
  'can_approve' | 'changes_github_workflows' | 'changes_build_scripts' | 'private_request_on_public_github'
>

export function RequestCiApprovalFacts({
  author,
  authorRecord,
  diffStat,
  headOid,
  triage,
  error,
}: {
  author: RequestActorSummaryResponse | null
  authorRecord: RequestAuthorRecordResponse | null
  diffStat: RequestDiffStatResponse | null
  headOid: string
  triage: RequestCiApprovalTriage
  error: string | null
}) {
  const workflowWarning = requestChecksWorkflowWarning(triage)
  const buildScriptWarning = requestChecksBuildScriptWarning(triage)
  const publicNote = requestPublicChecksNote(triage)
  const changes = diffStatWithChanges(diffStat)
  const handle = author ? actorHandle(author) : null
  const record = authorRecord ? authorRecordSummary(authorRecord) : null

  return (
    <>
      <p>Run CI for this revision. This does not approve or merge the contribution.</p>
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-xs">
        {handle || record ? (
          <>
            <dt className="text-muted-foreground">Author</dt>
            <dd className="min-w-0 text-foreground">
              {[handle, record].filter(Boolean).join(' · ')}
            </dd>
          </>
        ) : null}
        {changes ? (
          <>
            <dt className="text-muted-foreground">Visible diff</dt>
            <dd aria-label={diffStatLabel(changes)} className="flex flex-wrap items-center gap-1.5 tabular-nums text-foreground">
              <span>{diffStatFilesLabel(changes.changed_files)}</span>
              {diffStatHasLines(changes) ? (
                <>
                  <span aria-hidden="true" className="text-muted-foreground">·</span>
                  <span className="text-success-strong">+{abbreviatedCount(changes.additions)}</span>
                  <span className="text-danger-strong">−{abbreviatedCount(changes.deletions)}</span>
                </>
              ) : null}
            </dd>
          </>
        ) : null}
        <dt className="text-muted-foreground">Revision</dt>
        <dd className="min-w-0 break-all font-mono text-foreground">{headOid}</dd>
      </dl>
      {workflowWarning ? <p className="text-warning-strong">{workflowWarning}</p> : null}
      {buildScriptWarning ? <p className="text-warning-strong">{buildScriptWarning}</p> : null}
      {publicNote ? <p className="text-warning-strong">{publicNote}</p> : null}
      {error ? <p className="text-danger-strong" role="alert">{error}</p> : null}
    </>
  )
}

export function RequestQueueCiApprovalDialog({
  title,
  author,
  authorRecord,
  diffStat,
  headOid,
  triage,
  pending,
  error,
  onClose,
  onConfirm,
}: {
  title: string
  author: RequestActorSummaryResponse | null
  authorRecord: RequestAuthorRecordResponse | null
  diffStat: RequestDiffStatResponse | null
  headOid: string
  triage: RequestCiApprovalTriage
  pending: boolean
  error: string | null
  onClose: () => void
  onConfirm: () => Promise<boolean>
}) {
  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!pending && await onConfirm()) onClose()
  }

  return (
    <Dialog.Root
      onOpenChange={(open) => {
        if (!open && !pending) onClose()
      }}
      open
    >
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-background/80 backdrop-blur-sm" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] max-w-md -translate-x-1/2 -translate-y-1/2 gap-4 content-start overflow-y-auto rounded-lg border border-[var(--border-strong)] bg-popover p-4 text-popover-foreground sm:p-6 shadow-[var(--shadow-pop)] outline-none">
          <div className="grid gap-1">
            <Dialog.Title className="text-base font-semibold leading-6">Allow CI to run?</Dialog.Title>
            <Dialog.Description className="text-sm leading-5 text-muted-foreground [overflow-wrap:anywhere]">
              {title}
            </Dialog.Description>
          </div>
          <form className="grid gap-3 text-sm [overflow-wrap:anywhere]" onSubmit={(event) => void submit(event)}>
            <RequestCiApprovalFacts
              author={author}
              authorRecord={authorRecord}
              diffStat={diffStat}
              error={error}
              headOid={headOid}
              triage={triage}
            />
            <div className="mt-1 flex justify-end gap-2">
              <Button disabled={pending} onClick={onClose} size="sm" type="button" variant="secondary">
                Cancel
              </Button>
              <Button disabled={pending} size="sm" type="submit">
                {pending ? <LoaderCircle className="animate-spin" /> : null}
                Allow CI to run
              </Button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  )
}
