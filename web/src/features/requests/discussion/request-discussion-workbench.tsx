import type { RequestParams } from '@/api/types'
import type { RequestActorSummaryResponse, RequestSummaryResponse } from '@/api/types.generated'
import { mainScrollContainer } from '@/components/main-content'
import { Button } from '@/components/ui/button'
import { useTakeServerRendered } from '@/lib/use-hydrated'
import { CircleAlert, LoaderCircle, MessagesSquare } from 'lucide-react'
import { useSearch } from '@tanstack/react-router'
import { use, useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import {
  readRequestDiscussionScroll,
  readRequestThreadHeights,
  requestDiscussionCacheKey,
  writeRequestDiscussionPlace,
  type RequestDiscussionState,
} from './request-discussion-cache'
import { RequestDiscussionComposer } from './request-discussion-composer'
import { RestoreDiscussionScrollContext } from './request-discussion-scroll-context'
import type { RequestDiscussionActions } from './request-discussion-store'
import { useRequestDiscussionState, useRequestDiscussionStore } from './request-discussion-store'
import { RequestDiscussionThread } from './request-discussion-thread'
import { DRAWN_THREADS_MAX, skipKnownThreadsUntilIdle, threadHeights } from './request-discussion-thread-heights'

type RequestDiscussionWorkbenchProps = {
  actions: RequestDiscussionActions
  actor: RequestActorSummaryResponse
  focusedDiscussionId?: string
  params: RequestParams
  pending: ReactNode
  repoId: string
  viewerId: string
  request: RequestSummaryResponse
  unavailable: ReactNode
}

export function RequestDiscussionWorkbench(props: RequestDiscussionWorkbenchProps) {
  const cacheKey = requestDiscussionCacheKey({
    repoId: props.repoId,
    requestId: props.params.request_id,
    viewerId: props.viewerId,
  })
  const { actions, focusedDiscussionId, params } = props
  const loadFirstPage = useCallback(
    () => actions.loadFirstPage({ ...params, discussion_id: focusedDiscussionId }),
    [actions, focusedDiscussionId, params],
  )
  const discussion = useRequestDiscussionState(cacheKey, loadFirstPage)
  if (discussion.value) return <RetainedRequestDiscussion {...props} cacheKey={cacheKey} state={discussion.value} />
  return discussion.status === 'failed' ? props.unavailable : props.pending
}

function pushIdentityAcrossRepeatedHeads({ head_oid, pushed_at_unix }: NonNullable<RequestDiscussionWorkbenchProps['request']['change']>) {
  return `${head_oid}@${pushed_at_unix ?? ''}`
}

function RetainedRequestDiscussion({
  actions,
  actor,
  cacheKey,
  focusedDiscussionId,
  params,
  request,
  state,
}: RequestDiscussionWorkbenchProps & { cacheKey: string; state: RequestDiscussionState }) {
  const store = useRequestDiscussionStore({
    actions,
    actor,
    cacheKey,
    params,
    requestActivityVersion: request.activity_version,
    latestPush: request.change && pushIdentityAcrossRepeatedHeads(request.change),
    state,
  })
  const [activeComposer, setActiveComposer] = useState<string | null>(null)
  const closeComposer = useCallback((id: string) => {
    setActiveComposer((current) => current === id ? null : current)
  }, [])
  const { author_user_id, permissions, state: requestState } = request
  const threadRequest = useMemo(
    () => ({ author_user_id, permissions, state: requestState }),
    [author_user_id, permissions, requestState],
  )

  const stackOpen = useSearch({ strict: false, select: (search) => search.stack })
  const restoreScroll = use(RestoreDiscussionScrollContext)
  const shouldRestore = useEffectEvent(() => restoreScroll && !stackOpen && !focusedDiscussionId)
  const takeServerRendered = useTakeServerRendered()
  const threadsRef = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    return threadsRef.current ? skipKnownThreadsUntilIdle(threadsRef.current, readRequestThreadHeights(store.cacheKey)) : undefined
  }, [store.cacheKey, store.discussions])

  useLayoutEffect(() => {
    const scrollContainer = mainScrollContainer()
    if (!scrollContainer) return
    const threads = threadsRef.current
    if (!takeServerRendered() && shouldRestore()) scrollContainer.scrollTop = readRequestDiscussionScroll(store.cacheKey)
    return () => {
      writeRequestDiscussionPlace(store.cacheKey, {
        scrollTop: scrollContainer.scrollTop,
        threadHeights: threads ? threadHeights(threads) : new Map(),
      })
    }
  }, [store.cacheKey, takeServerRendered])

  const focusedLoaded = focusedDiscussionId !== undefined && store.collection.byId.has(focusedDiscussionId)
  useEffect(() => {
    if (!focusedDiscussionId || !focusedLoaded) return
    const frame = requestAnimationFrame(() => {
      document
        .querySelector(`#discussion-${CSS.escape(focusedDiscussionId)}`)
        ?.scrollIntoView({ block: 'start' })
    })
    return () => cancelAnimationFrame(frame)
  }, [focusedDiscussionId, focusedLoaded, store.cacheKey])

  const canStartDiscussion =
    request.permissions.can_open_discussion &&
    !['Closed', 'Merged'].includes(request.state)

  return (
    <section aria-label="Request discussion" className="request-section pb-8 shadow-[inset_0_1px_var(--border)]">
      <h2 className={`request-section-mark ${!store.discussions.length && canStartDiscussion ? 'top-8' : 'top-4'}`} title="Discussion">
        <MessagesSquare aria-hidden className="size-[18px]" />
        <span className="sr-only">Discussion</span>
      </h2>
      {store.error ? (
        <div
          className="flex items-center gap-2 border-b border-border py-3 text-sm text-destructive"
          role="alert"
        >
          <CircleAlert className="size-4" />
          {store.error}
        </div>
      ) : null}

      {store.collection.nextCursor ? (
        <div className="border-b border-border py-4 text-center">
          <Button
            aria-busy={store.loadingMore}
            disabled={store.loadingMore}
            onClick={() => void store.loadMore()}
            size="sm"
            type="button"
            variant="secondary"
          >
            {store.loadingMore ? <LoaderCircle className="animate-spin" /> : null}
            Load earlier discussions
          </Button>
        </div>
      ) : null}

      {store.discussions.length > 0 ? (
        <div data-skip-threads={store.discussions.length > DRAWN_THREADS_MAX || undefined} ref={threadsRef}>
          {store.discussions.map((discussion) => (
            <RequestDiscussionThread
              actor={actor}
              composerOpen={activeComposer === discussion.id}
              discussion={discussion}
              key={`${store.cacheKey}\0${discussion.id}`}
              onExpandedChange={store.setExpanded}
              onMarkRead={store.markRead}
              onCloseComposer={closeComposer}
              onOpenComposer={setActiveComposer}
              onPatch={store.patch}
              onRetryRoot={store.retry}
              params={params}
              request={threadRequest}
            />
          ))}
        </div>
      ) : (
        !canStartDiscussion && <p className="mt-3 text-sm text-muted-foreground">No discussions yet.</p>
      )}

      {canStartDiscussion ? (
        <div className="mt-5">
          <RequestDiscussionComposer
            ask={request.state === 'Asked' ? request.ask?.text_markdown : undefined}
            onSubmit={store.create}
          />
        </div>
      ) : null}
    </section>
  )
}
