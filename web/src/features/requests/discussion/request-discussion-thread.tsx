import type { RequestSummaryResponse } from '@/api/types.generated'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { reopenDiscussion, requestDiscussionThreadActions, resolveDiscussion } from '@/routes/-request-discussion-actions'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { mainScrollContainer } from '@/components/main-content'
import {
  Check,
  ChevronDown,
  CircleAlert,
  LoaderCircle,
  MessageSquare,
  RotateCcw,
  FileCode,
} from 'lucide-react'
import { memo, useEffect, useRef, useEffectEvent, useState, type ReactNode } from 'react'
import { compactDiscussionSummary } from './discussion-preview-text'
import { RequestDiscussionByline } from './request-discussion-byline'
import { RequestReplyComposer } from './request-discussion-composer'
import { RequestDiscussionMarkdown } from './request-discussion-markdown'
import { REQUEST_DISCUSSION_CONTENT_CLASS } from '../detail/request-content-layout'
import { discussionRepliesAreCollapsed } from './request-discussion-model'
import { replyTargetFromFragment } from './request-discussion-reply-presentation'
import {
  RequestDiscussionReplyList,
  RequestDiscussionUnreadBoundary,
} from './request-discussion-reply-list'
import type {
  RequestDiscussion,
  RequestDiscussionView,
} from './request-discussion-types'
import { useRequestAttachments } from '../attachments/request-attachment-context'
import { useRequestDiscussionReplies } from './use-request-discussion-replies'
import {
  discussionAuthorName,
  discussionResolverName,
  discussionAuthorUserId,
} from './request-discussion-author'
import { Link } from '@tanstack/react-router'
import { displayRouteFilePath } from '@/lib/route-file'
import { shortOid } from '@/lib/short-oid'
import { lineRangeLabel } from '../changes/request-changes-line-discussions'

export const RequestDiscussionThread = memo(function RequestDiscussionThread({
  actor,
  request,
  reference,
  composerOpen,
  discussion,
  onExpandedChange,
  onMarkRead,
  onOpenComposer,
  onCloseComposer,
  onPatch,
  onRetryRoot,
  params,
}: {
  actor: { handle: string; id: string }
  request: Pick<RequestSummaryResponse, 'author_user_id' | 'permissions' | 'state'>
  reference?: ReactNode
  composerOpen: boolean
  discussion: RequestDiscussionView
  onExpandedChange: (discussionId: string, expanded: boolean) => void
  onMarkRead?: (discussion: RequestDiscussion) => Promise<void>
  onOpenComposer: (discussionId: string) => void
  onCloseComposer: (discussionId: string) => void
  onPatch: (discussion: RequestDiscussion) => void
  onRetryRoot?: (discussion: RequestDiscussionView) => Promise<boolean>
  params: { owner: string; repo: string; request_id: string }
}) {
  const { isMaintainer } = useRequestAttachments()
  const canResolve = actor.id !== 'anonymous' && !discussion.pending && !['Closed', 'Merged'].includes(request.state) && (
    isMaintainer ||
    actor.id === discussionAuthorUserId(discussion.author) ||
    actor.id === request.author_user_id
  )
  const collapsed = discussionRepliesAreCollapsed(discussion)
  const {
    availableReplies,
    canPostReply,
    hasOlderReplies,
    loadOlderReplies,
    loadReplyTarget,
    loadingReplies,
    olderReplyCount,
    postReply,
    quotedReply,
    replyError,
    setQuotedReply,
    unreadContentFullyExposed,
  } = useRequestDiscussionReplies({
    actions: requestDiscussionThreadActions,
    actor,
    canReply: request.permissions.can_reply_to_discussion && !discussion.pending,
    canResolve,
    discussion,
    onExpandedChange,
    onPatch,
    params,
  })

  async function submitReply(body: string, submissionId: string, waitAfterReply = false) {
    const posted = await postReply(body, submissionId, { waitAfterReply })
    if (posted) onCloseComposer(discussion.id)
    return posted
  }

  const readMarkerRef = useRequestDiscussionReadMarker({
    collapsed,
    contentFullyExposed: unreadContentFullyExposed,
    discussion,
    onMarkRead,
  })
  const inDiff = Boolean(reference)
  useEffect(() => {
    if (!inDiff || window.location.hash !== `#discussion-${discussion.id}`) return
    const frame = requestAnimationFrame(() => {
      document.getElementById(`discussion-${discussion.id}`)?.scrollIntoView({ block: 'center' })
    })
    return () => cancelAnimationFrame(frame)
  }, [discussion.id, inDiff])

  const observedReplyHashRef = useRef<string | null>(null)
  const attemptedReplyHashRef = useRef<string | null>(null)
  const handledReplyHashRef = useRef<string | null>(null)
  const disclosureRef = useRef<HTMLButtonElement>(null)
  const replyRegionRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    let active = true
    function resolveReplyHash() {
      const hash = window.location.hash
      if (observedReplyHashRef.current !== hash) {
        observedReplyHashRef.current = hash
        attemptedReplyHashRef.current = null
        handledReplyHashRef.current = null
      }
      const replyTarget = replyTargetFromFragment(hash)
      if (!replyTarget || replyTarget.discussionId !== discussion.id) return
      if (handledReplyHashRef.current === hash) return
      const hashHandled = attemptedReplyHashRef.current === hash
      if (collapsed && !hashHandled) {
        onExpandedChange(discussion.id, true)
        return
      }
      const { replyId } = replyTarget
      const target = document.getElementById(`reply-${replyId}`)
      if (target) {
        target.scrollIntoView({ block: 'center' })
        target.focus({ preventScroll: true })
        attemptedReplyHashRef.current = hash
        handledReplyHashRef.current = hash
        return
      }
      if (hashHandled) return
      attemptedReplyHashRef.current = hash
      void loadReplyTarget(replyId).then(() => {
        if (!active) return
        requestAnimationFrame(resolveReplyHash)
      })
    }

    resolveReplyHash()
    window.addEventListener('hashchange', resolveReplyHash)
    return () => {
      active = false
      window.removeEventListener('hashchange', resolveReplyHash)
    }
  }, [availableReplies, collapsed, discussion.id, loadReplyTarget, onExpandedChange])

  useEffect(() => {
    if (!composerOpen) setQuotedReply(null)
  }, [composerOpen, setQuotedReply])

  useEffect(() => {
    if (!collapsed || !replyRegionRef.current?.contains(document.activeElement)) return
    disclosureRef.current?.focus()
  }, [collapsed])

  useEffect(() => {
    if (!collapsed || !composerOpen) return
    const delay = window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 180
    const timer = window.setTimeout(() => onCloseComposer(discussion.id), delay)
    return () => window.clearTimeout(timer)
  }, [collapsed, composerOpen, discussion.id, onCloseComposer])

  function openComposer() {
    if (composerOpen) {
      const editor = document.getElementById(`discussion-${discussion.id}`)?.querySelector('textarea')
      editor?.focus()
      editor?.form?.scrollIntoView({ block: 'nearest' })
    }
    onExpandedChange(discussion.id, true)
    onOpenComposer(discussion.id)
  }

  function toggleReplies() {
    onExpandedChange(discussion.id, collapsed)
  }

  async function loadOlderWithoutJump() {
    const firstReplyId = availableReplies.at(0)?.id
    const firstReply = firstReplyId
      ? document.querySelector<HTMLElement>(`#reply-${CSS.escape(firstReplyId)}`)
      : null
    const topBefore = firstReply?.getBoundingClientRect().top
    const loading = loadOlderReplies()
    if (!firstReply || topBefore === undefined) return loading
    await loading
    requestAnimationFrame(() => {
      const topAfter = firstReply.getBoundingClientRect().top
      const scrollContainer = mainScrollContainer()
      if (scrollContainer) scrollContainer.scrollTop += topAfter - topBefore
    })
  }

  const rootUnread =
    discussion.unread_count > 0 && discussion.opened_position > discussion.read_through_position
  const visibleReplies = composerOpen && canPostReply
    ? availableReplies.filter((reply) => reply.pending !== 'failed')
    : availableReplies
  const replyCount = Math.max(discussion.reply_count, visibleReplies.length)
  const hasReplies = replyCount > 0
  const replyRegionId = `discussion-${discussion.id}-replies`

  const resolved = discussion.status === 'Resolved'
  const [changingStatus, setChangingStatus] = useState(false)
  const [statusError, setStatusError] = useState<string | null>(null)

  async function changeStatus() {
    setChangingStatus(true)
    setStatusError(null)
    try {
      const transition = resolved ? reopenDiscussion : resolveDiscussion
      const result = await transition({ data: { ...params, discussion_id: discussion.id } })
      onPatch(result.discussion)
    } catch (error) {
      setStatusError(resourceErrorMessage(error, 'Discussion status could not be changed.'))
    } finally {
      setChangingStatus(false)
    }
  }

  const composer = canPostReply && composerOpen ? (
    <div className="mt-2">
      <RequestReplyComposer
        discussionId={discussion.id}
        recipient={discussionAuthorName(discussion.author)}
        onCancel={() => onCloseComposer(discussion.id)}
        onCancelQuote={() => setQuotedReply(null)}
        onSubmit={submitReply}
        quote={quotedReply ? {
          author: discussionAuthorName(quotedReply.author),
          body: compactDiscussionSummary(quotedReply.body_markdown),
          id: quotedReply.id,
        } : null}
        reopen={resolved}
        waitAfterReply={request.permissions.can_wait_after_reply
          ? (body, submissionId) => submitReply(body, submissionId, true)
          : undefined}
      />
    </div>
  ) : null

  return (
    <article
      className="request-discussion-thread min-w-0 scroll-mt-4 pt-4 pb-2"
      id={`discussion-${discussion.id}`}
    >
      {rootUnread ? <RequestDiscussionUnreadBoundary /> : null}
      <div className="min-w-0">
        <RequestDiscussionByline
          author={discussion.author}
          createdAtUnix={discussion.created_at_unix}
        >
          {discussion.unread_count > 0 ? (
            <Badge variant="info">{discussion.unread_count} new</Badge>
          ) : null}
          {resolved ? (
            <span className="inline-flex items-center gap-1 text-xs text-success-strong">
              <Check className="size-3.5" />
              {discussion.resolved_by
                ? `Resolved by ${discussionResolverName(discussion.resolved_by)}`
                : 'Resolved'}
            </span>
          ) : null}
          {discussion.pending === 'sending' ? (
            <span className="text-xs text-muted-foreground">Posting…</span>
          ) : null}
          {discussion.pending === 'failed' ? <Badge variant="danger">Failed to post</Badge> : null}
          {hasReplies ? (
            <button
              aria-controls={replyRegionId}
              aria-expanded={!collapsed}
              aria-label={`${collapsed ? 'Show' : 'Hide'} ${replyCount} ${replyCount === 1 ? 'reply' : 'replies'}`}
              className="inline-flex min-h-6 max-w-full items-center gap-1 rounded-md px-2 text-left text-xs text-muted-foreground transition-colors hover:bg-muted/35 hover:text-foreground"
              onClick={toggleReplies}
              ref={disclosureRef}
              type="button"
            >
              <ChevronDown
                aria-hidden="true"
                className={`size-3.5 shrink-0 transition-transform duration-200 ${collapsed ? '-rotate-90' : ''}`}
              />
              <span className="shrink-0 font-medium">
                {replyCount} {replyCount === 1 ? 'reply' : 'replies'}
              </span>
            </button>
          ) : null}
        </RequestDiscussionByline>
        {reference ?? (discussion.anchor ? (
          <RequestDiscussionAnchor anchor={discussion.anchor} discussionId={discussion.id} params={params} />
        ) : null)}

        <RequestDiscussionMarkdown
          className={`mt-1 ${REQUEST_DISCUSSION_CONTENT_CLASS} ${inDiff ? 'text-sm leading-[1.55]' : 'text-[15px] leading-6'}`}
          source={discussion.body_markdown}
        />

        <div
          aria-hidden={collapsed}
          className={`grid [overflow-anchor:none] transition-[grid-template-rows,opacity,transform] duration-180 ease-[cubic-bezier(0.2,0.8,0.2,1)] motion-reduce:duration-0 ${collapsed ? 'grid-rows-[0fr] -translate-y-1 opacity-0' : 'grid-rows-[1fr] translate-y-0 opacity-100'}`}
          id={replyRegionId}
          inert={collapsed}
          ref={replyRegionRef}
        >
          <div className="min-h-0 overflow-hidden">
            {visibleReplies.length > 0 || hasOlderReplies ? (
              <div className="ml-2 pb-1 pl-2 min-[701px]:pl-4">
                {hasOlderReplies ? (
                  <button
                    className="mb-2 inline-flex items-center gap-1.5 text-xs font-medium text-muted-foreground hover:text-foreground disabled:cursor-wait disabled:opacity-70"
                    aria-busy={loadingReplies}
                    disabled={loadingReplies}
                    onClick={() => void loadOlderWithoutJump()}
                    type="button"
                  >
                    {`${olderReplyCount} earlier ${olderReplyCount === 1 ? 'reply' : 'replies'}`}
                    {loadingReplies ? <LoaderCircle className="size-3.5 animate-spin" /> : null}
                  </button>
                ) : null}
                <RequestDiscussionReplyList
                  canReply={canPostReply}
                  quoteId={quotedReply?.id}
                  discussionCreatedAtUnix={discussion.created_at_unix}
                  onQuote={(quoted) => {
                    setQuotedReply(quoted)
                    openComposer()
                  }}
                  onRetry={(failedReply) =>
                    void postReply(failedReply.body_markdown, failedReply.id, {
                      replyToReplyId:
                        failedReply.reply_to?.id ?? failedReply.optimistic_reply_to_reply_id ?? null,
                      retryReference: failedReply.reply_to,
                      waitAfterReply: failedReply.optimistic_wait_after_reply,
                    })
                  }
                  readThroughPosition={discussion.read_through_position}
                  replies={visibleReplies}
                  showUnreadBoundary={
                    discussion.unread_count > 0 && !rootUnread && unreadContentFullyExposed
                  }
                />
              </div>
            ) : null}

            {replyError ? (
              <p className="mt-3 flex items-center gap-2 text-sm text-destructive" role="alert">
                <CircleAlert className="size-4" />
                {replyError}
              </p>
            ) : null}
          </div>
        </div>

        {composer}
        {!composer && (
          <div className="-ml-2 flex flex-wrap items-center gap-x-1 empty:hidden">
            {canPostReply ? (
              <Button
                className="mt-1 px-2 text-[13px] text-success max-sm:h-9.5"
                disabled={changingStatus}
                onClick={openComposer}
                size="sm"
                type="button"
                variant="ghost"
              >
                <MessageSquare />
                Reply
              </Button>
            ) : null}
            {canResolve ? (
              <Button
                className="mt-1 px-2 text-[13px] text-muted-foreground max-sm:h-9.5"
                disabled={changingStatus}
                onClick={() => void changeStatus()}
                size="sm"
                type="button"
                variant="ghost"
              >
                {changingStatus ? <LoaderCircle className="animate-spin" /> : resolved ? <RotateCcw /> : <Check />}
                {resolved ? 'Reopen' : 'Resolve'}
              </Button>
            ) : null}
            {discussion.pending === 'failed' && onRetryRoot ? (
              <Button onClick={() => void onRetryRoot(discussion)} size="sm" type="button" variant="secondary">
                <RotateCcw />
                Retry
              </Button>
            ) : null}
          </div>
        )}

        {statusError && <p className="text-sm text-destructive" role="alert">{statusError}</p>}
        {onMarkRead && <span aria-hidden="true" className="block h-px" ref={readMarkerRef} />}
      </div>
    </article>
  )
})

function RequestDiscussionAnchor({
  anchor,
  discussionId,
  params,
}: {
  anchor: NonNullable<RequestDiscussion['anchor']>
  discussionId: string
  params: { owner: string; repo: string; request_id: string }
}) {
  const label = requestDiscussionAnchorLabel(anchor)

  return (
    <Link
      aria-label={label}
      hash={anchor.lines ? `discussion-${discussionId}` : undefined}
      className="inline-flex min-h-8 max-w-full items-center gap-1 rounded text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
      params={{
        owner: params.owner,
        repo: params.repo,
        requestId: params.request_id,
      }}
      search={(current) => ({
        view: current.view,
        commit: anchor.commit_oid ?? undefined,
        path: anchor.path ?? undefined,
        revision: anchor.revision_id,
      })}
      title={label}
      to="/$owner/$repo/requests/$requestId/changes"
    >
      <FileCode aria-hidden="true" className="size-3.5 shrink-0" />
      <span aria-hidden="true" className="text-xs [overflow-wrap:anywhere]">
        {anchor.path ? `${displayRouteFilePath(anchor.path)} · ` : null}
        rev {anchor.revision_position}
        {anchor.lines ? ` · L${lineSpan(anchor.lines)}` : null}
        {anchor.latest?.kind === 'mapped' ? ` → L${lineSpan(anchor.latest)}` : null}
        {anchor.latest?.kind === 'outdated' ? ' · outdated' : null}
      </span>
    </Link>
  )
}

function requestDiscussionAnchorLabel(
  anchor: NonNullable<RequestDiscussion['anchor']>,
) {
  const commit = anchor.commit_oid
    ? ` at commit ${shortOid(anchor.commit_oid)}`
    : ''
  const path = anchor.path ? ` for ${displayRouteFilePath(anchor.path)}` : ''
  const lines = anchor.lines ? ` ${lineRangeLabel(anchor.lines)}` : ''
  const latest = anchor.latest?.kind === 'outdated'
    ? ', outdated on the latest revision'
    : anchor.latest?.kind === 'mapped' && anchor.lines
      ? `, now ${lineRangeLabel({ ...anchor.lines, start_line: anchor.latest.start_line, end_line: anchor.latest.end_line })} on the latest revision`
      : ''
  return `View revision ${anchor.revision_position} changes${path}${lines}${commit}${latest}`
}

function lineSpan(lines: { start_line: number; end_line: number }) {
  return lines.start_line === lines.end_line ? `${lines.start_line}` : `${lines.start_line}-${lines.end_line}`
}

function useRequestDiscussionReadMarker({
  collapsed,
  contentFullyExposed,
  discussion,
  onMarkRead,
}: {
  collapsed: boolean
  contentFullyExposed: boolean
  discussion: RequestDiscussionView
  onMarkRead?: (discussion: RequestDiscussion) => Promise<void>
}) {
  const markerRef = useRef<HTMLSpanElement>(null)
  const attemptedPositionRef = useRef<number | null>(null)
  const [markerVisible, setMarkerVisible] = useState(false)

  useEffect(() => {
    const marker = markerRef.current
    if (!marker || collapsed) return
    const observer = new IntersectionObserver(
      ([entry]) => {
        const visible = Boolean(entry?.isIntersecting)
        if (!visible) attemptedPositionRef.current = null
        setMarkerVisible(visible)
      },
      { threshold: 1 },
    )
    observer.observe(marker)
    return () => observer.disconnect()
  }, [collapsed])

  const markRead = useEffectEvent((item: RequestDiscussion) => onMarkRead?.(item))

  useEffect(() => {
    if (
      !markerVisible ||
      collapsed ||
      discussion.unread_count === 0 ||
      discussion.pending ||
      !contentFullyExposed
    ) return
    if (attemptedPositionRef.current === discussion.last_activity_position) return
    attemptedPositionRef.current = discussion.last_activity_position
    void markRead(discussion)
  }, [markerVisible, collapsed, contentFullyExposed, discussion])

  return markerRef
}
