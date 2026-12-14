import type { RepoParams } from '@/api/types'
import type { LinkedRequestResponse, RequestSummaryResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { Popover } from '@/components/ui/popover'
import { Link, useRouter } from '@tanstack/react-router'
import { Code, Copy, Ellipsis, Link2 } from 'lucide-react'
import { useRef, useState } from 'react'
import { RequestConfirmDialog } from './request-confirm-dialog'
import { requestCloseCommand, requestCloseDraft } from './request-close-model'
import { RequestCloseReasonField } from './request-close-reason-field'
import type { RequestChangeCommands } from './request-detail-model'
import { RequestOutcomeIcon } from './request-outcome-icon'
import type { RequestActionController } from './use-request-actions'
import { copyText } from '@/lib/clipboard'

const ITEM_CLASS = 'flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs hover:bg-muted focus-visible:bg-muted focus-visible:outline-2 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-45 [&_svg]:size-3.5'
const MENU_WIDTH_PX = 240
const VIEWPORT_EDGE_MARGIN_PX = 8
const MENU_CLEARANCE_PX = MENU_WIDTH_PX + VIEWPORT_EDGE_MARGIN_PX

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
  const [align, setAlign] = useState<'start' | 'end'>('end')
  const {
    can_close: canClose,
    can_read_change: canReadChange,
  } = request.permissions
  const needsReason = Boolean(request.ask)
  const command = requestCloseCommand(draft, resolvedBy)
  const router = useRouter()

  return (
    <>
      <Popover
        align={align}
        className="w-60 rounded-md p-1"
        label="More request actions"
        renderPanel={(close) => (
          <>
            <button className={ITEM_CLASS} type="button" onClick={() => {
              const location = router.buildLocation({ to: '/$owner/$repo/requests/$requestId', params: { ...params, requestId: request.id }, search: {} })
              void copyText(new URL(location.href, window.location.origin).href)
              close()
            }}>
              <Link2 aria-hidden /> Copy request link
            </button>
            {changeCommands?.attach ? (
              <CopyCommandItem command={changeCommands.attach} label="Copy command to add a change" onCopy={close} />
            ) : null}
            {changeCommands ? (
              <CopyCommandItem command={changeCommands.resolve} label="Copy start command" onCopy={close} />
            ) : null}
            {canReadChange ? (
              <Link
                className={ITEM_CLASS}
                onClick={close}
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
                disabled={disabled}
                onClick={() => {
                  close()
                  setDraft(requestCloseDraft(resolvedBy))
                  setClosing(true)
                }}
                type="button"
              >
                <RequestOutcomeIcon outcome="closed" />
                Close request
              </button>
            ) : null}
          </>
        )}
        renderTrigger={({ onClick, ref, ...props }) => (
          <Button
            aria-label="More request actions"
            onClick={(event) => {
              const { right } = event.currentTarget.getBoundingClientRect()
              setAlign(right < MENU_CLEARANCE_PX ? 'start' : 'end')
              onClick()
            }}
            ref={(element) => {
              ref.current = element
              triggerRef.current = element
            }}
            size="icon-sm"
            title="More request actions"
            type="button"
            variant="ghost"
            {...props}
          >
            <Ellipsis />
          </Button>
        )}
      />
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

function CopyCommandItem({ command, label, onCopy }: { command: string; label: string; onCopy: () => void }) {
  return (
    <button
      className={ITEM_CLASS}
      onClick={() => {
        onCopy()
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
