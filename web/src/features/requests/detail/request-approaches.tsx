import type { RepoParams } from '@/api/types'
import type { RequestDetailResponse } from '@/api/types.generated'
import { Link } from '@tanstack/react-router'
import { ChevronDown, GitFork } from 'lucide-react'
import { Fragment } from 'react'
import { RequestCreateDialog } from '../workspace/request-create-dialog'
import { RequestDisclosure } from './request-disclosure'
import { FACT_LINK_CLASS, LinkedRequestLink } from './request-fact-link'
import { requestStatusLabel, requestStatusMark } from './request-labels'
import { RequestStateMark } from './request-state-mark'

export function ApproachFacts({ detail, params }: { detail: RequestDetailResponse; params: RepoParams }) {
  const { links, request } = detail
  const winner = links.alternatives.find(other => other.state === 'Merged')
  return (
    <>
      {winner && (
        <p className="mt-2 basis-full text-[13px] text-muted-foreground [overflow-wrap:anywhere]">
          <LinkedRequestLink params={params} request={winner} /> was merged instead.
          {request.state === 'Draft' && ' You can keep working on this draft, but it can no longer be submitted.'}
        </p>
      )}
      {links.derived_from.length > 0 && (
        <p className="mt-2 basis-full text-[13px] text-muted-foreground [overflow-wrap:anywhere]">
          Derived from {links.derived_from.map(({ request, revision_id }, index) => (
            <Fragment key={request.id}>
              {index > 0 && (index === links.derived_from.length - 1 ? ' and ' : ', ')}
              <Link
                className={FACT_LINK_CLASS}
                params={{ ...params, requestId: request.id }}
                preload={false}
                search={current => ({ view: current.view, comparison: 'request', revision: revision_id })}
                title={`View the source revision of ${request.title}`}
                to="/$owner/$repo/requests/$requestId/changes"
              >
                {request.title} · {revision_id.slice(-7)}
              </Link>
            </Fragment>
          ))}
        </p>
      )}
    </>
  )
}

export function RequestApproaches({ canCreate, detail, params, scope }: {
  canCreate: boolean
  detail: RequestDetailResponse
  params: RepoParams
  scope: string
}) {
  const { links, request } = detail
  const create = { alternativeTo: request.id, params, scope, view: request.view, disabled: !canCreate }
  const approaches = [
    { ...request, author: detail.author, status: request.mergeability.status, revision_id: links.revision_id },
    ...links.alternatives,
  ].sort((a, b) => a.handle.localeCompare(b.handle))
  const sources = approaches.flatMap(({ id, title, state, revision_id }) =>
    state === 'Open' && revision_id ? [{ id, title, revision_id }] : [])
  const competing = request.state === 'Open' && links.alternatives.some(other => other.state === 'Open')
  return (
    <RequestDisclosure
      defaultOpen={competing}
      label="Alternatives"
      renderTrigger={trigger => (
        <button className="request-check-toggle" type="button" {...trigger}>
          <GitFork aria-hidden className="request-action-icon" />
          Alternatives ({links.alternatives.length})
          <ChevronDown aria-hidden />
        </button>
      )}
      renderPanel={() => (
        <>
          <ul className="review-tree [--level:0]">
            {approaches.map(other => {
              const current = other.id === request.id
              return (
                <li aria-current={current ? 'page' : undefined} key={other.id}>
                  <RequestStateMark className="size-3.5" mark={requestStatusMark(other.status)} />
                  <div className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
                    {current ? <span>{other.title}</span> : <LinkedRequestLink params={params} request={other} />}
                    {other.author && <span className="text-xs font-normal text-muted-foreground">{other.author.handle}</span>}
                    <span className="ml-auto text-xs font-normal text-muted-foreground">{requestStatusLabel(other.status)}</span>
                  </div>
                </li>
              )
            })}
          </ul>
          <div className="mt-2 flex flex-wrap gap-1 empty:hidden">
            <RequestCreateDialog {...create} kind="draft" />
            <RequestCreateDialog {...create} kind="draft" sources={sources} />
          </div>
        </>
      )}
    />
  )
}
