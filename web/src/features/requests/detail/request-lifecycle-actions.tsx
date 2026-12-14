import { Button } from '@/components/ui/button'
import { shortOid } from '@/lib/short-oid'
import { CheckCircle2, GitBranch, RotateCcw } from 'lucide-react'
import { useState } from 'react'
import { RequestConfirmDialog } from './request-confirm-dialog'
import { stackContinuation } from './request-stack-model'
import { useRequestState } from './request-state-context'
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

type Dialog = 'attach' | 'merge' | 'submit' | null

export function RequestLifecycleActions({
  actions,
  autoMerge,
  request,
  viewerId,
}: {
  actions: RequestActionController
  autoMerge: RequestAutoMergeController
  request: RequestSummaryResponse
  viewerId: string
}) {
  const [dialog, setDialog] = useState<Dialog>(null)
  const [branch, setBranch] = useState(request.ask?.suggested_branch_name ?? '')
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
      <div className="flex min-w-0 flex-wrap items-center justify-end gap-2">
        {permissions.can_start_work ? (
          <Button disabled={busy} onClick={() => void actions.run({ action: 'start_work' })} size="sm" type="button">
            <GitBranch />
            I’ll make the change
          </Button>
        ) : null}
        {permissions.can_attach_change && (
          <Button disabled={busy} onClick={() => setDialog('attach')} size="sm" type="button" variant="secondary">
            <GitBranch /> Add branch
          </Button>
        )}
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
        confirmDisabled={!branch.trim() || !permissions.can_attach_change}
        confirmLabel="Add branch"
        onConfirm={() => actions.run({ action: 'attach_change', name: branch.trim() })}
        onOpenChange={(open) => setDialog(open ? 'attach' : null)}
        open={dialog === 'attach'}
        pending={actions.pending === 'attach_change'}
        title="Add a branch to this ask?"
      >
        <p>This starts a change on the existing ask. Its title and discussion stay visible to readers of the ask.</p>
        <label className="grid gap-1">
          Branch name
          <input className="min-w-0 rounded border border-input bg-secondary p-2 text-foreground" maxLength={48} onChange={(event) => setBranch(event.target.value)} required value={branch} />
        </label>
        {actions.error && <span role="alert">{actions.error}</span>}
      </RequestConfirmDialog>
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
        <div className="grid max-h-[50dvh] gap-2 overflow-y-auto [overflow-wrap:anywhere]">
          <p>This merges “{request.title}” into main.</p>
          <p className="font-mono text-xs">{mergeHead ? shortOid(mergeHead) : null} → main</p>
          <AfterMerge />
        </div>
      </RequestConfirmDialog>
    </>
  )
}

function AfterMerge() {
  const { state } = useRequestState()
  if (!state) return null
  const { next, open, more } = stackContinuation(state.detail.stack_navigation.children)
  if (next) return <p>After merging, you’ll go to {next.handle} · {next.title} for review.</p>
  if (!open.length && !more) return null
  return (
    <div>
      {open.length > 0 && (
        <>
          <p>After merging, choose what to review next.</p>
          <ul className="list-inside list-disc">
            {open.map((node) => <li key={node.id}>{node.handle} · {node.title}</li>)}
          </ul>
        </>
      )}
      {more && <p>More requests are available. Cancel to load them in the stack before merging.</p>}
    </div>
  )
}
