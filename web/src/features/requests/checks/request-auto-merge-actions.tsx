import type { RequestSummaryResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { shortOid } from '@/lib/short-oid'
import { Clock3, LoaderCircle, X } from 'lucide-react'
import { useState } from 'react'
import { RequestConfirmDialog } from '../detail/request-confirm-dialog'
import { autoMergeAuthorizer } from './request-auto-merge-model'
import { canMergeRequest } from '../detail/request-lifecycle-model'
import type { RequestAutoMergeController } from './use-request-auto-merge'

type Dialog =
  | {
    expectedHeadOid: string
    expectedRevisionId: string
    kind: 'authorize'
  }
  | {
    expectedIntentId: string
    headOid: string
    kind: 'cancel'
  }
  | null

export function RequestAutoMergeActions({
  autoMerge,
  disabled,
  onDialogOpenChange,
  request,
  viewerId,
}: {
  autoMerge: RequestAutoMergeController
  disabled: boolean
  onDialogOpenChange: (open: boolean) => void
  request: RequestSummaryResponse
  viewerId: string
}) {
  const [dialog, setDialog] = useState<Dialog>(null)
  const { status } = autoMerge
  const intent = status.intent
  const revisionId = status.revision_id
  const headOid = status.head_oid
  const active = intent?.status === 'Active'
  const pending = autoMerge.pending !== null
  const canOffer = status.can_enable && !canMergeRequest(request)

  function openDialog(next: Exclude<Dialog, null>) {
    setDialog(next)
    onDialogOpenChange(true)
  }

  function closeDialog(open: boolean) {
    if (open) return
    setDialog(null)
    onDialogOpenChange(false)
  }

  return (
    <>
      {active ? (
        <span
          aria-live="polite"
          className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs"
        >
          <span className="inline-flex items-center gap-1.5 font-medium text-foreground">
            <Clock3 className="size-3.5 text-info-strong" />
            Auto-merge enabled
          </span>
          <span className="text-muted-foreground">
            {autoMergeAuthorizer(intent.actor, viewerId)} · {shortOid(intent.head_oid)}
            {status.waiting_reason ? ` · ${status.waiting_reason}` : ''}
          </span>
          {status.can_cancel ? (
            <Button
              aria-label="Cancel auto-merge"
              disabled={disabled || pending}
              onClick={() => openDialog({
                expectedIntentId: intent.id,
                headOid: intent.head_oid,
                kind: 'cancel',
              })}
              className="h-6 px-1.5 text-xs"
              size="sm"
              type="button"
              variant="ghost"
            >
              {autoMerge.pending === 'cancel'
                ? <LoaderCircle className="animate-spin" />
                : <X />}
              Cancel
            </Button>
          ) : null}
        </span>
      ) : null}
      {!active && canOffer && revisionId && headOid ? (
        <Button
          disabled={disabled || pending}
          onClick={() => openDialog({
            expectedHeadOid: headOid,
            expectedRevisionId: revisionId,
            kind: 'authorize',
          })}
          size="sm"
          type="button"
          variant="success"
        >
          {autoMerge.pending === 'authorize'
            ? <LoaderCircle className="animate-spin" />
            : <Clock3 className="request-action-icon" />}
          Enable auto-merge
        </Button>
      ) : null}

      {dialog?.kind === 'authorize' ? (
        <RequestConfirmDialog
          confirmLabel="Enable auto-merge"
          onConfirm={() => autoMerge.authorize({
            expected_head_oid: dialog.expectedHeadOid,
            expected_revision_id: dialog.expectedRevisionId,
          })}
          onOpenChange={closeDialog}
          open
          pending={autoMerge.pending === 'authorize'}
          title="Enable auto-merge?"
        >
          <p>
            Scope will merge “{request.title}” when this exact revision’s required CI passes and it is ready to merge.
            A new push ends this authorization.
          </p>
          <dl className="grid min-w-0 gap-1 text-xs">
            <div className="grid min-w-0 grid-cols-[4.5rem_minmax(0,1fr)] gap-2">
              <dt>Commit</dt>
              <dd className="break-all font-mono text-foreground">{dialog.expectedHeadOid}</dd>
            </div>
          </dl>
        </RequestConfirmDialog>
      ) : null}
      {dialog?.kind === 'cancel' ? (
        <RequestConfirmDialog
          confirmLabel="Cancel auto-merge"
          destructive
          onConfirm={() => autoMerge.cancel({
            expected_intent_id: dialog.expectedIntentId,
          })}
          onOpenChange={closeDialog}
          open
          pending={autoMerge.pending === 'cancel'}
          title="Cancel auto-merge?"
        >
          <p>
            This request will stay open when CI passes. CI that is already running will continue.
          </p>
          <p className="font-mono text-xs">{shortOid(dialog.headOid)} → main</p>
        </RequestConfirmDialog>
      ) : null}
    </>
  )
}
