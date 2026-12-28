import type { RepoParams } from '@/api/types'
import type { RequestBacklogPageResponse, RequestQueueItemResponse, RequestQueueNextStep, RequestQueueSection, ViewId } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { PageContent } from '@/components/page-header'
import { Link } from '@tanstack/react-router'
import { ChevronRight, CircleCheck, CircleDashed, GitPullRequest, Lightbulb, PanelLeftOpen } from 'lucide-react'
import type { ReactNode } from 'react'
import { useHydrated } from '@/lib/use-hydrated'
import { featuredAsk } from '../public-request-model'
import { PublicRequestStart } from '../public-requests'
import { REQUEST_QUEUE_SECTION_ORDER, type RequestQueuePages } from './request-list-model'
import { RequestAgeLabel } from './request-age-label'
import { REQUEST_NEXT_STEP_ACTIONS, requestConflictsWithMain, requestStatusLabel } from './request-workspace-model'

const row = '-mx-2 flex min-h-12 items-center gap-3 rounded-md px-2 py-2.5 text-sm transition-colors hover:bg-secondary focus-visible:outline-2 focus-visible:outline-ring [&>svg]:size-4 [&>svg]:shrink-0'
const title = 'min-w-0 flex-1 [overflow-wrap:anywhere]'
const meta = 'max-w-[38%] text-right text-xs text-muted-foreground [overflow-wrap:anywhere]'
const heading = 'flex items-center gap-2 border-b border-border pb-2 text-sm font-semibold'
const steps: Partial<Record<RequestQueueNextStep, string>> = {
  ...REQUEST_NEXT_STEP_ACTIONS,
  review: 'Review',
  reply: 'Reply',
  revisit: 'Revisit',
  submit: 'Submit',
}
const preserveView = (current: { view?: ViewId }) => ({ view: current.view })

export function RequestIndexRow({ params, item }: { params: RepoParams; item: RequestQueueItemResponse }) {
  const { request, attention, next_step: step } = item
  const hydrated = useHydrated()
  const attentionNeeded = attention.group === 'needs_you'
  const Icon = attentionNeeded ? GitPullRequest : attention.group === 'done' ? CircleCheck : CircleDashed
  const conflicts = requestConflictsWithMain(item)
  const action = item.open_approaches > 1 ? null : conflicts ? requestStatusLabel(item, hydrated) : steps[step]
  return (
    <Link className={row} params={{ ...params, requestId: request.id }} preload={false} search={preserveView} to="/$owner/$repo/requests/$requestId">
      <Icon aria-hidden className={attentionNeeded ? 'text-success' : 'text-muted-foreground'} />
      <span className={title}>{item.approach_title ?? request.title}</span>
      {attentionNeeded && action ? (
        <span className={`flex max-w-[40%] items-center gap-1 text-right text-xs font-medium ${step === 'fix_checks' || conflicts ? 'text-danger-strong' : 'text-success-strong'}`}>
          {action}<ChevronRight aria-hidden className="size-3.5 shrink-0" />
        </span>
      ) : <span className={meta}>{requestStatusLabel(item, hydrated)}</span>}
    </Link>
  )
}

function Group({ label, rows, more, folded = false }: {
  label: string
  rows: ReactNode[]
  more?: ReactNode
  folded?: boolean
}) {
  if (!rows.length && !more) return null
  const text = <>{label}<span className="text-xs font-normal text-muted-foreground tabular-nums">{rows.length}{more && '+'}</span></>
  return folded ? (
    <details className="group">
      <summary className="flex min-h-10 cursor-pointer list-none items-center gap-2 text-sm font-medium text-muted-foreground hover:text-foreground [&::-webkit-details-marker]:hidden">
        <ChevronRight aria-hidden className="size-3.5 group-open:rotate-90" />{text}
      </summary>
      {rows}{more}
    </details>
  ) : <section><h2 className={heading}>{text}</h2>{rows}{more}</section>
}

export function RequestIndex({
  asks, loading, loadingAsks, onLoadMore, onLoadMoreAsks, pages, params, tools, capture, onShowSidebar, cloneUrl,
}: {
  asks: RequestBacklogPageResponse
  loading: boolean
  loadingAsks: boolean
  onLoadMore: (section: RequestQueueSection) => void
  onLoadMoreAsks: () => void
  pages: RequestQueuePages
  params: RepoParams
  tools: ReactNode
  capture: ReactNode
  onShowSidebar: () => void
  cloneUrl: string | null
}) {
  const queued = new Set(REQUEST_QUEUE_SECTION_ORDER.flatMap(s => pages[s].requests.map(item => item.request.id)))
  const backlog = asks.requests.filter(ask => !queued.has(ask.id))
  const featured = cloneUrl && featuredAsk(params.owner, backlog)
  const render = (item: RequestQueueItemResponse) => <RequestIndexRow item={item} key={item.request.id} params={params} />
  const needs = pages.active.requests.filter(item => item.attention.group === 'needs_you')
  const working = pages.active.requests.filter(item => item.attention.group !== 'needs_you')
  const askRow = (ask: typeof backlog[number]) => (
    <Link className={row} key={ask.id} params={{ ...params, requestId: ask.id }} preload={false} search={preserveView} to="/$owner/$repo/requests/$requestId">
      {ask.worker ? <CircleDashed aria-hidden className="text-muted-foreground" /> : <Lightbulb aria-hidden className="text-muted-foreground" />}
      <span className={title}>{ask.title}</span>
      <span className={meta}>{ask.worker ? '@' + ask.worker.handle : ask === featured ? 'Feedback wanted' : <RequestAgeLabel unix={ask.asked_at_unix} />}</span>
    </Link>
  )
  function more(section: RequestQueueSection) {
    return pages[section].next_cursor ? (
      <Button disabled={loading} onClick={() => onLoadMore(section)} size="sm" variant="ghost">Show more</Button>
    ) : null
  }
  const activeMore = more('active')
  const progress = [...working.map(render), ...pages.unclaimed.requests.map(render), ...backlog.filter(a => a.worker).map(askRow)]
  const empty = !queued.size && !backlog.length
  return (
    <PageContent>
      <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
        <h1 className="page-title">Requests</h1>
        <div className="flex flex-wrap items-center gap-1">
          {tools}
          <Button aria-label="Show sidebar" onClick={onShowSidebar} size="icon-sm" title="Show sidebar [" variant="ghost">
            <PanelLeftOpen className="text-muted-foreground" />
          </Button>
        </div>
      </div>
      {capture}
      <div className="mt-7 space-y-7">
        {empty && (cloneUrl ? <PublicRequestStart cloneUrl={cloneUrl} params={params} /> : <p className="text-sm text-muted-foreground">No requests yet.</p>)}
        <Group label="Needs me" rows={needs.map(render)} more={needs.length ? activeMore : null} />
        <Group
          label="In progress"
          rows={progress}
          more={needs.length ? more('unclaimed') : activeMore ?? more('unclaimed')}
        />
        <Group
          label="Ideas"
          rows={backlog.filter(a => !a.worker).map(askRow)}
          more={asks.next_cursor && <Button disabled={loadingAsks} onClick={onLoadMoreAsks} size="sm" variant="ghost">Show more ideas</Button>}
        />
        <Group folded label="Set aside" rows={pages.set_aside.requests.map(render)} more={more('set_aside')} />
        <Group folded label="Completed" rows={pages.done.requests.map(render)} more={more('done')} />
      </div>
    </PageContent>
  )
}
