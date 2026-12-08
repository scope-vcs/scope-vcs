import type { RepoParams } from '@/api/types'
import type { RequestQueueNextStep, RequestState } from '@/api/types.generated'
import { Link } from '@tanstack/react-router'
import type { CSSProperties, Ref } from 'react'
import { createPortal } from 'react-dom'
import { RequestStatusGlyph } from '../detail/request-status-glyph'
import { RequestTitleTooltip } from './request-title-tooltip'
import './request-workspace-rail-hint.css'

const RAIL_HINT_VIEWPORT_MARGIN = 8

export type RailHintRequest = {
  id: string
  title: string
  nextStep: RequestQueueNextStep
  state: RequestState
  status: string
  age: string | undefined
  depth: number
  hovered: boolean
}

export type RailHint =
  | { title: string; details: string[] }
  | { requests: RailHintRequest[]; stack: boolean }

export function RequestRailHint({
  hint,
  left,
  params,
  top,
}: {
  hint: RailHint
  left: number
  params: RepoParams
  top: number
}) {
  return createPortal(
    <div
      aria-hidden="true"
      className="request-workspace-rail-hint"
      ref={alignHoveredRequest}
      style={{ left, top }}
    >
      {'requests' in hint ? (
        <ol className="request-workspace-rail-hint-requests" data-stack={hint.stack || undefined}>
          {hint.requests.map((request) => (
            <li
              data-hovered={request.hovered || undefined}
              data-nested={request.depth > 0 || undefined}
              key={request.id}
              style={{ '--stack-depth': request.depth } as CSSProperties}
            >
              {hint.stack ? (
                <RequestTitleTooltip side="right" title={request.title}>
                  {(titleRef) => (
                    <Link
                      params={{ ...params, requestId: request.id }}
                      preload="intent"
                      search={(current) => ({ view: current.view })}
                      tabIndex={-1}
                      to="/$owner/$repo/requests/$requestId"
                    >
                      <RailHintRequestLine request={request} titleRef={titleRef} />
                    </Link>
                  )}
                </RequestTitleTooltip>
              ) : (
                <span>
                  <RailHintRequestLine request={request} />
                </span>
              )}
            </li>
          ))}
        </ol>
      ) : (
        <>
          <span className="block font-medium">{hint.title}</span>
          {hint.details.map((detail) => (
            <span className="block text-muted-foreground" key={detail}>
              {detail}
            </span>
          ))}
        </>
      )}
    </div>,
    document.body,
  )
}

function RailHintRequestLine({ request, titleRef }: { request: RailHintRequest; titleRef?: Ref<HTMLSpanElement> }) {
  return (
    <>
      <span className="request-workspace-rail-hint-step-slot" title={request.status}>
        <RequestStatusGlyph className="request-status-glyph" nextStep={request.nextStep} state={request.state} />
      </span>
      <span className="request-workspace-rail-hint-title" ref={titleRef}>
        {request.title}
      </span>
      {request.age && <span className="request-workspace-rail-hint-age">{request.age}</span>}
    </>
  )
}

function alignHoveredRequest(hint: HTMLDivElement | null) {
  const firstLine = hint?.querySelector('[data-hovered] .request-workspace-rail-hint-step-slot')
  if (!hint || !firstLine) return
  const line = firstLine.getBoundingClientRect()
  const hovered = line.top - hint.getBoundingClientRect().top + line.height / 2
  const anchor = hint.offsetTop
  const highest = RAIL_HINT_VIEWPORT_MARGIN - anchor
  const lowest = window.innerHeight - RAIL_HINT_VIEWPORT_MARGIN - hint.offsetHeight - anchor
  hint.style.setProperty('--hint-shift', `${Math.max(highest, Math.min(-hovered, lowest))}px`)
  hint.scrollTop = hovered - hint.clientHeight / 2
}
