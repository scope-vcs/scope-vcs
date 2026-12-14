import type { RepoParams } from '@/api/types'
import type { LinkedRequestResponse, RequestSummaryResponse } from '@/api/types.generated'
import { Link, useRouter } from '@tanstack/react-router'
import { Code, Copy, Link2 } from 'lucide-react'
import { useRef, useState } from 'react'
import { RequestConfirmDialog } from './request-confirm-dialog'
import { requestCloseCommand, requestCloseDraft } from './request-close-model'
import { RequestCloseReasonField } from './request-close-reason-field'
import type { RequestChangeCommands } from './request-detail-model'
import { RequestOutcomeIcon } from './request-outcome-icon'
import type { RequestActionController } from './use-request-actions'
import { copyText } from '@/lib/clipboard'

const ITEM_CLASS = 'flex min-h-8 items-center gap-2 rounded px-2 py-1.5 text-left text-xs hover:bg-muted focus-visible:bg-muted focus-visible:outline-2 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-45 [&_svg]:size-3.5'
export function RequestMoreMenu({
  actions,
  changeCommands,
  disabled,
  params,
  request,
  resolvedBy,
}: {
  actions: RequestActionController
  changeCommands: RequestChangeCommands | null
  disabled: boolean
  params: RepoParams
  request: RequestSummaryResponse
  resolvedBy: readonly LinkedRequestResponse[]
}) {
  const triggerRef = useRef<HTMLButtonElement | null>(null)
  const [closing, setClosing] = useState(false)
  const [draft, setDraft] = useState(() => requestCloseDraft(resolvedBy))
  const {
    can_close: canClose,
    can_read_change: canReadChange,
  } = request.permissions
  const needsReason = Boolean(request.ask)
  const command = requestCloseCommand(draft, resolvedBy)
  const router = useRouter()

  return (
    <>
      <button className={ITEM_CLASS} type="button" onClick={() => {
        const location = router.buildLocation({ to: '/$owner/$repo/requests/$requestId', params: { ...params, requestId: request.id }, search: {} })
        void copyText(new URL(location.href, window.location.origin).href)
      }}>
        <Link2 aria-hidden /> Copy request link
      </button>
      {changeCommands?.attach ? (
        <CopyCommandItem command={changeCommands.attach} label="Copy command to add a change" />
      ) : null}
      {changeCommands ? (
        <CopyCommandItem command={changeCommands.resolve} label="Copy start command" />
      ) : null}
      {canReadChange ? (
        <Link
          className={ITEM_CLASS}
          params={params}
          search={(current) => ({ request: request.id, view: current.view })}
          to="/$owner/$repo/code"
        >
          <Code aria-hidden="true" />
          Browse code
        </Link>
      ) : null}
      {canClose ? (
        <button
          className={`${ITEM_CLASS} text-danger`}
          ref={triggerRef}
          disabled={disabled}
          onClick={() => {
            setDraft(requestCloseDraft(resolvedBy))
            setClosing(true)
          }}
          type="button"
        >
          <RequestOutcomeIcon outcome="closed" />
          Close request
        </button>
      ) : null}
      <RequestConfirmDialog
        confirmDisabled={needsReason && command === null}
        confirmLabel="Close request"
        destructive
        onConfirm={() => actions.run({ action: 'close', ...(needsReason ? command : null) })}
        onOpenChange={setClosing}
        open={closing}
        pending={actions.pending === 'close'}
        returnFocus={triggerRef}
        title="Close this request?"
      >
        {needsReason ? (
          <>
            <p>This request will close and remain in request history.</p>
            <RequestCloseReasonField
              draft={draft}
              legend="Why is it closing?"
              onChange={setDraft}
              resolvedBy={resolvedBy}
            />
            {actions.error ? <p className="text-danger-strong first-letter:uppercase" role="alert">{actions.error}</p> : null}
          </>
        ) : request.submitted_at_unix === null ? (
          <p>This draft request will be permanently deleted.</p>
        ) : (
          <p>This submitted request will close and remain in request history.</p>
        )}
      </RequestConfirmDialog>
    </>
  )
}

function CopyCommandItem({ command, label }: { command: string; label: string }) {
  return (
    <button
      className={ITEM_CLASS}
      onClick={() => {
        void copyText(command)
      }}
      title={command}
      type="button"
    >
      <Copy aria-hidden="true" />
      {label}
    </button>
  )
}
