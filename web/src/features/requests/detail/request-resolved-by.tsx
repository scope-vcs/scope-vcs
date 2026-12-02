import type { RepoParams } from '@/api/types'
import type { LinkedRequestResponse } from '@/api/types.generated'
import { useId } from 'react'
import type { RequestResolutionProgress } from './request-detail-model'
import { LinkedRequestLink } from './request-fact-link'
import { REQUEST_LINK_WORDS, requestStatusMark, requestStatusPhrase } from './request-labels'
import { RequestStateMark } from './request-state-mark'

export function RequestResolvedBy({
  params,
  progress,
  requests,
}: {
  params: RepoParams
  progress: RequestResolutionProgress | null
  requests: readonly LinkedRequestResponse[]
}) {
  const headingId = useId()
  if (requests.length === 0 && !progress) return null
  return (
    <section
      aria-labelledby={headingId}
      className="mt-2 -mb-px border-y border-border px-(--app-inset) py-2.5 text-xs leading-5"
    >
      <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
        <h2 className="text-muted-foreground" id={headingId}>{REQUEST_LINK_WORDS.resolvedBy}</h2>
        {progress ? <ResolutionProgress progress={progress} /> : null}
      </div>
      {requests.length > 0 ? (
        <ul className="mt-1">
          {requests.map((request) => (
            <li className="flex min-w-0 items-start gap-2.5 py-[3px]" key={request.id}>
              <RequestStateMark className="mt-[3px] size-3.5" mark={requestStatusMark(request.status)} />
              <span className="flex min-w-0 flex-wrap gap-x-2.5 [overflow-wrap:anywhere]">
                <LinkedRequestLink className="text-foreground" params={params} request={request} />
                <span className="text-muted-foreground">
                  {request.author ? `${request.author.handle}, ` : null}
                  {requestStatusPhrase(request.status)}
                </span>
              </span>
            </li>
          ))}
        </ul>
      ) : null}
    </section>
  )
}

function ResolutionProgress({ progress }: { progress: RequestResolutionProgress }) {
  const percent = Math.round((progress.merged / progress.total) * 100)
  return (
    <p className="flex min-w-0 items-center gap-2 text-foreground">
      <span
        aria-hidden="true"
        className="h-1 w-20 shrink-0 overflow-hidden rounded-full bg-muted"
      >
        <span className="block h-full rounded-full bg-success" style={{ width: `${percent}%` }} />
      </span>
      <span className="tabular-nums">{progress.label}</span>
    </p>
  )
}
