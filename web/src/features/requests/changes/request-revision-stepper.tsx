import type { RequestComparisonMode, RequestRevisionListResponse } from '@/api/types.generated'
import { RelativeTimestamp } from '@/components/timestamp'
import { shortOid } from '@/lib/short-oid'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { ChevronDown, ChevronLeft, ChevronRight } from 'lucide-react'
import { useId, useState, type ReactNode } from 'react'
import { actorHandle } from '../detail/request-actor'

type RequestRouteParams = { owner: string; repo: string; requestId: string }
type Revision = RequestRevisionListResponse['revisions'][number]

const STEP_CLASS = 'flex min-h-8 min-w-7 items-center justify-center gap-1 rounded-md px-1 pointer-coarse:min-h-10 pointer-coarse:min-w-8'

export function RequestRevisionStepper({
  params,
  revisions,
  selectedRevisionId,
}: {
  params: RequestRouteParams
  revisions: RequestRevisionListResponse
  selectedRevisionId: string | null
}) {
  const [open, setOpen] = useState(false)
  const listId = useId()
  const list = revisions.revisions
  const index = list.findIndex(({ id }) => id === selectedRevisionId)
  const selected = list[index]
  if (!selected) return null
  const older = list[index - 1] ?? null
  const newer = list[index + 1] ?? null

  return (
    <>
      <div className="ml-auto flex items-center gap-0.5">
        <StepLink params={params} revision={older}>
          <ChevronLeft aria-hidden="true" className="size-3.5" />
          <span className="sr-only @[40rem]:not-sr-only">Older</span>
        </StepLink>
        <button
          aria-controls={listId}
          aria-expanded={open}
          className={cn(STEP_CLASS, 'bg-muted px-2 font-medium hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring')}
          onClick={() => setOpen(!open)}
          type="button"
        >
          Revision {selected.position}
          <ChevronDown aria-hidden="true" className={cn('size-3.5', open && 'rotate-180')} />
        </button>
        <StepLink params={params} revision={newer}>
          <span className="sr-only @[40rem]:not-sr-only">Newer</span>
          <ChevronRight aria-hidden="true" className="size-3.5" />
        </StepLink>
      </div>
      <ul
        aria-label="Request revisions"
        className="order-2 max-h-[min(20rem,45dvh)] min-w-0 basis-full overflow-y-auto border-y border-border py-1"
        hidden={!open}
        id={listId}
      >
        {open && [...list].reverse().map((revision) => (
          <li key={revision.id}>
            <Link
              aria-current={revision.id === selected.id ? 'true' : undefined}
              className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-md px-2 py-2 hover:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring aria-[current]:bg-muted"
              onClick={() => setOpen(false)}
              params={params}
              search={revisionSearch(revision)}
              to="/$owner/$repo/requests/$requestId/changes"
            >
              <span className="font-medium">
                Revision {revision.position}
                {revision.id === list.at(-1)?.id ? ' · latest' : null}
              </span>
              <span className="text-muted-foreground wrap-anywhere">
                {actorHandle(revision.actor)} · <RelativeTimestamp value={revision.created_at_unix} /> · {revision.commits.length} {revision.commits.length === 1 ? 'commit' : 'commits'}
              </span>
              {revision.new_head_oid && (
                <code className="ml-auto text-muted-foreground" title={revision.new_head_oid}>
                  {shortOid(revision.new_head_oid)}
                </code>
              )}
            </Link>
          </li>
        ))}
      </ul>
    </>
  )
}

function revisionSearch(revision: Revision) {
  return (current: { view?: string; comparison?: RequestComparisonMode }) => ({
    view: current.view,
    revision: revision.id,
    comparison: current.comparison,
    commit: current.comparison === 'commit' ? revision.commits.at(-1)?.oid : undefined,
  })
}

function StepLink({
  children,
  params,
  revision,
}: {
  children: ReactNode
  params: RequestRouteParams
  revision: Revision | null
}) {
  if (!revision) {
    return <span aria-disabled="true" className={cn(STEP_CLASS, 'text-muted-foreground/60')}>{children}</span>
  }
  return (
    <Link
      className={cn(STEP_CLASS, 'hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring')}
      params={params}
      search={revisionSearch(revision)}
      title={`Revision ${revision.position}`}
      to="/$owner/$repo/requests/$requestId/changes"
    >
      {children}
    </Link>
  )
}
