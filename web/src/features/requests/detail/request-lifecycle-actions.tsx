import { Button } from '@/components/ui/button'
import { shortOid } from '@/lib/short-oid'
import { CheckCircle2, GitBranch, GitMerge, RotateCcw } from 'lucide-react'
import { useState } from 'react'
import { requestMergeabilityLabel } from './request-labels'
import { RequestConfirmDialog } from './request-confirm-dialog'
import { stackContinuation } from './request-stack-model'
import { useRequestState } from './request-state-context'
import { RequestAutoMergeActions } from '../checks/request-auto-merge-actions'
import {
  canMergeRequest,
  hasRequestAutoMergeActions,
  hasRequestLifecycleActions,
  requestSubmitsForReview,
} from './request-lifecycle-model'
import type { RequestActionController } from './use-request-actions'
import type { RequestAutoMergeController } from '../checks/use-request-auto-merge'
import type { RequestSummaryResponse } from '@/api/types.generated'

type Dialog = 'attach' | 'submit' | null
export type MergePreview = { head: string; alternativeRevisions: string[] }

export function RequestLifecycleActions({
  actions,
  autoMerge,
  request,
  viewerId,
  mergePreview,
  setMergePreview,
  mergeOnly = false,
}: {
  mergePreview: MergePreview | null
  setMergePreview: (preview: MergePreview | null) => void
  mergeOnly?: boolean
  actions: RequestActionController
  autoMerge: RequestAutoMergeController
  request: RequestSummaryResponse
  viewerId: string
}) {
  const [dialog, setDialog] = useState<Dialog>(null)
  const [branch, setBranch] = useState(request.ask?.suggested_branch_name ?? '')
  const [autoMergeDialogOpen, setAutoMergeDialogOpen] = useState(false)
  const { state } = useRequestState()
  const alternatives = state?.detail.links.alternatives ?? []
  const competing = alternatives.filter(other => other.state === 'Open')
  const decided = alternatives.some(other => other.state === 'Merged')
  const mergeHead = mergePreview?.head ?? null
  const changed = request.state === 'Open' && actions.pending !== 'merge' && mergePreview && (mergePreview.alternativeRevisions.length !== competing.length ||
    competing.some(other => !other.revision_id || !mergePreview.alternativeRevisions.includes(other.revision_id)))
  const busy = actions.pending !== null || autoMerge.pending !== null
  const permissions = request.permissions
  const canMerge = canMergeRequest(request)
  const newHead = mergeHead !== request.change?.head_oid ? request.change?.head_oid : null
  const publicRequest = requestSubmitsForReview(request)
  const submitLabel = publicRequest ? 'Request review' : 'Mark ready'

  const hasAutoMergeAction = hasRequestAutoMergeActions(
    autoMerge.status,
    autoMergeDialogOpen,
  )

  if (mergeHead === null && !hasRequestLifecycleActions(request) && !hasAutoMergeAction) return null

  return (
    <>
      <div className="contents">
        {!mergeOnly && <>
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
          {permissions.can_reopen && !decided ? (
            <Button disabled={busy} onClick={() => void actions.run({ action: 'reopen' })} size="sm" type="button" variant="secondary">
              <RotateCcw />
              Reopen
            </Button>
          ) : null}
          {permissions.can_submit && !decided ? (
            <Button disabled={busy} onClick={() => setDialog('submit')} size="sm" type="button">
              <CheckCircle2 />
              {submitLabel}
            </Button>
          ) : null}
        </>}
        {canMerge && request.change ? (
          <Button disabled={busy || mergeHead !== null} onClick={() => {
            if (request.change) setMergePreview({ head: request.change.head_oid, alternativeRevisions: competing.flatMap(other => other.revision_id ?? []) })
          }} size="sm" type="button" variant="success">
            {mergeOnly && <GitMerge aria-hidden />}
            Merge
          </Button>
        ) : null}
        {((!mergeOnly && !competing.length) || autoMerge.status.intent?.status === 'Active') && <RequestAutoMergeActions
          autoMerge={autoMerge}
          disabled={busy}
          onDialogOpenChange={setAutoMergeDialogOpen}
          request={request}
          viewerId={viewerId}
        />}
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
        confirmDisabled={decided || !permissions.can_submit}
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
        confirmDisabled={mergeHead === null || Boolean(newHead) || Boolean(changed) || !canMerge || busy}
        onConfirm={async () => {
          if (!mergePreview || changed) return false
          const merged = await actions.run({
            action: 'merge', expected_head_oid: mergePreview.head,
            expected_alternative_revision_ids: mergePreview.alternativeRevisions,
          })
          if (!merged) setMergePreview(null)
          return merged
        }}
        onOpenChange={() => setMergePreview(null)}
        open={mergeHead !== null}
        pending={actions.pending === 'merge'}
        title="Merge this request?"
      >
        <div className="grid max-h-[50dvh] gap-2 overflow-y-auto [overflow-wrap:anywhere]">
          {mergeOnly && <p className="font-medium">Scope · {requestMergeabilityLabel(request)}</p>}
          <p>This merges “{request.title}” into main.</p>
          <p className="font-mono text-xs">{mergeHead ? shortOid(mergeHead) : null} → main</p>
          {newHead ? (
            <p className="text-warning-strong" role="alert">
              A new push arrived ({shortOid(newHead)}). Cancel and review Changes before merging.
            </p>
          ) : changed ? (
            <p className="text-warning-strong" role="alert">The open alternatives changed. Cancel and review them before merging.</p>
          ) : (
            <>
              {competing.length > 0 && (
                <div>
                  <p className="font-medium">This also closes {competing.length === 1 ? 'this alternative' : 'these alternatives'}.</p>
                  <ul className="list-inside list-disc">
                    {competing.map(other => <li key={other.id}>{other.handle} · {other.title}</li>)}
                  </ul>
                  <p>Requests stacked on a closed alternative may be blocked.</p>
                </div>
              )}
              <AfterMerge />
            </>
          )}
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
