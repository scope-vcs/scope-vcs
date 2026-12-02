import { Button } from '@/components/ui/button'
import { shortOid } from '@/lib/short-oid'
import { cn } from '@/lib/utils'
import { CheckCircle2, GitBranch, RotateCcw } from 'lucide-react'
import { type Ref, useState } from 'react'
import { RequestConfirmDialog } from './request-confirm-dialog'
import { RequestAutoMergeActions } from '../checks/request-auto-merge-actions'
import {
  canMergeRequest,
  requestMergeHeld,
  hasRequestAutoMergeActions,
  hasRequestLifecycleActions,
  requestSubmitsForReview,
} from './request-lifecycle-model'
import type { RequestActionController } from './use-request-actions'
import type { RequestAutoMergeController } from '../checks/use-request-auto-merge'
import type { RequestSummaryResponse } from '@/api/types.generated'

type Dialog = 'merge' | 'submit' | null

export function RequestLifecycleActions({
  actions,
  autoMerge,
  className,
  ref,
  request,
  viewerId,
}: {
  actions: RequestActionController
  autoMerge: RequestAutoMergeController
  className?: string
  ref?: Ref<HTMLDivElement>
  request: RequestSummaryResponse
  viewerId: string
}) {
  const [dialog, setDialog] = useState<Dialog>(null)
  const [mergeHead, setMergeHead] = useState(request.change?.head_oid ?? null)
  const [autoMergeDialogOpen, setAutoMergeDialogOpen] = useState(false)
  const busy = actions.pending !== null || autoMerge.pending !== null
  const permissions = request.permissions
  const canMerge = canMergeRequest(request)
  const mergeHeld = requestMergeHeld(request)
  const publicRequest = requestSubmitsForReview(request)
  const submitLabel = publicRequest ? 'Request review' : 'Mark ready'

  const hasAutoMergeAction = hasRequestAutoMergeActions(
    autoMerge.status,
    autoMergeDialogOpen,
  )

  if (!hasRequestLifecycleActions(request) && !hasAutoMergeAction) return null

  return (
    <>
      <div className={cn('flex flex-wrap items-center gap-2', className)} ref={ref}>
        {permissions.can_start_work ? (
          <Button disabled={busy} onClick={() => void actions.run({ action: 'start_work' })} size="sm" type="button">
            <GitBranch />
            I’ll make the change
          </Button>
        ) : null}
        {permissions.can_release_work ? (
          <Button disabled={busy} onClick={() => void actions.run({ action: 'release_work' })} size="sm" type="button" variant="secondary">
            Release
          </Button>
        ) : null}
        {permissions.can_reopen ? (
          <Button disabled={busy} onClick={() => void actions.run({ action: 'reopen' })} size="sm" type="button" variant="secondary">
            <RotateCcw />
            Reopen
          </Button>
        ) : null}
        {permissions.can_submit ? (
          <Button disabled={busy} onClick={() => setDialog('submit')} size="sm" type="button">
            <CheckCircle2 />
            {submitLabel}
          </Button>
        ) : null}
        {canMerge && request.change ? (
          <Button disabled={busy} onClick={() => {
            setMergeHead(request.change?.head_oid ?? null)
            setDialog('merge')
          }} size="sm" type="button" variant="success">
            Merge
          </Button>
        ) : null}
        <RequestAutoMergeActions
          autoMerge={autoMerge}
          disabled={busy}
          onDialogOpenChange={setAutoMergeDialogOpen}
          request={request}
          viewerId={viewerId}
        />
        {mergeHeld && !autoMerge.status.can_enable &&
          autoMerge.status.intent?.status !== 'Active' ? (
          <Button disabled size="sm" title={request.mergeability.reason ?? request.mergeability.status} type="button" variant="success">
            Merge
          </Button>
        ) : null}
      </div>

      <RequestConfirmDialog
        confirmLabel={submitLabel}
        onConfirm={() => actions.run({ action: 'submit' })}
        onOpenChange={(open) => setDialog(open ? 'submit' : null)}
        open={dialog === 'submit'}
        pending={actions.pending === 'submit'}
        title={publicRequest ? 'Request maintainer review?' : 'Mark request ready?'}
      >
        <p>
          {publicRequest
            ? 'Send the current request to the repository maintainers for review. You can keep editing and pushing afterward.'
            : 'Mark the current maintainer request ready to merge. You can keep editing and pushing afterward.'}
        </p>
      </RequestConfirmDialog>
      <RequestConfirmDialog
        confirmLabel="Merge request"
        confirmDisabled={mergeHead === null}
        onConfirm={async () => {
          if (mergeHead === null) return false
          const merged = await actions.run({ action: 'merge', expected_head_oid: mergeHead })
          if (!merged) setDialog(null)
          return merged
        }}
        onOpenChange={(open) => setDialog(open ? 'merge' : null)}
        open={dialog === 'merge'}
        pending={actions.pending === 'merge'}
        title="Merge this request?"
      >
        <p>This completes “{request.title}” and merges its current head into main.</p>
        <p className="font-mono text-xs">
          {mergeHead ? shortOid(mergeHead) : null} → main
        </p>
      </RequestConfirmDialog>
    </>
  )
}
