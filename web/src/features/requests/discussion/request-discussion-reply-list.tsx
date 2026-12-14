import { Badge } from '@/components/ui/badge'
import { cn } from '@/lib/utils'
import type { ReactNode } from 'react'
import { Button } from '@/components/ui/button'
import { CornerLeftUp, MessageSquare, RotateCcw } from 'lucide-react'
import { compactDiscussionSummary } from './discussion-preview-text'
import { RequestDiscussionByline } from './request-discussion-byline'
import { RequestDiscussionMarkdown } from './request-discussion-markdown'
import { REQUEST_DISCUSSION_CONTENT_CLASS } from '../detail/request-content-layout'
import {
  replyFragment,
  sameCalendarDate,
  shouldGroupReplies,
} from './request-discussion-reply-presentation'
import { RelativeTimestamp } from '@/components/timestamp'
import { formatUnixDayLabel } from '@/lib/date-format'
import { useHydrated } from '@/lib/use-hydrated'
import type { RequestDiscussionReplyView } from './request-discussion-types'
import { discussionAuthorName } from './request-discussion-author'

export function RequestDiscussionReplyList({
  canReply,
  composer,
  quoteId,
  discussionCreatedAtUnix,
  onQuote,
  onRetry,
  readThroughPosition,
  replies,
  showUnreadBoundary,
}: {
  canReply: boolean
  composer: ReactNode
  quoteId?: string
  discussionCreatedAtUnix: number
  onQuote: (reply: RequestDiscussionReplyView) => void
  onRetry: (reply: RequestDiscussionReplyView) => void
  readThroughPosition: number
  replies: RequestDiscussionReplyView[]
  showUnreadBoundary: boolean
}) {
  const hydrated = useHydrated()
  const firstUnreadIndex = showUnreadBoundary
    ? replies.findIndex((reply) => reply.position > readThroughPosition)
    : -1

  return (
    <>
      {replies.map((reply, index) => {
        const previousReply = replies[index - 1] ?? null
        const startsNewDate = !sameCalendarDate(
          previousReply?.created_at_unix ?? discussionCreatedAtUnix,
          reply.created_at_unix,
          hydrated,
        )
        const startsUnread = index === firstUnreadIndex
        const grouped = shouldGroupReplies(previousReply, reply, {
          date: startsNewDate,
          unread: startsUnread,
        })

        return (
          <div key={reply.id}>
            {startsNewDate ? (
              <DiscussionBoundary
                label={formatUnixDayLabel(reply.created_at_unix, hydrated)}
              />
            ) : null}
            {startsUnread ? <DiscussionBoundary label="New" unread /> : null}
            <DiscussionReply
              canReply={canReply && quoteId !== reply.id}
              grouped={grouped}
              onQuote={onQuote}
              onRetry={onRetry}
              reply={reply}
            />
            {quoteId === reply.id && composer}
          </div>
        )
      })}
    </>
  )
}

export function RequestDiscussionUnreadBoundary() {
  return <DiscussionBoundary label="New" unread />
}

function DiscussionReply({
  canReply,
  grouped,
  onQuote,
  onRetry,
  reply,
}: {
  canReply: boolean
  grouped: boolean
  onQuote: (reply: RequestDiscussionReplyView) => void
  onRetry: (reply: RequestDiscussionReplyView) => void
  reply: RequestDiscussionReplyView
}) {
  return (
    <div
      className={cn('min-w-0 scroll-mt-32', !grouped && 'pt-1')}
      id={`reply-${reply.id}`}
      tabIndex={-1}
    >
      {grouped ? (
        <span className="sr-only">
          {discussionAuthorName(reply.author)}, <RelativeTimestamp value={reply.created_at_unix} />
        </span>
      ) : (
        <RequestDiscussionByline author={reply.author} createdAtUnix={reply.created_at_unix}>
          {reply.pending === 'sending' ? <span className="text-xs text-muted-foreground">Posting…</span> : null}
          {reply.pending === 'failed' ? <Badge variant="danger">Failed</Badge> : null}
        </RequestDiscussionByline>
      )}
      <ReplyReference reply={reply} />
      <RequestDiscussionMarkdown
        className={cn(REQUEST_DISCUSSION_CONTENT_CLASS, 'text-[15px] leading-[1.52]', !grouped && 'mt-1')}
        source={reply.body_markdown}
      />
      {canReply && !reply.pending ? (
        <Button
          aria-label={`Reply to ${discussionAuthorName(reply.author)}`}
          className="-ml-2 px-2 text-[13px] text-success max-sm:h-9.5"
          onClick={() => onQuote(reply)}
          size="sm"
          type="button"
          variant="ghost"
        >
          <MessageSquare />
          Reply
        </Button>
      ) : null}
      {reply.pending === 'failed' ? (
        <Button
          aria-label="Retry reply"
          className="text-destructive"
          onClick={() => onRetry(reply)}
          size="sm"
          type="button"
          variant="ghost"
        >
          <RotateCcw />
          Retry
        </Button>
      ) : null}
    </div>
  )
}

function ReplyReference({ reply }: { reply: RequestDiscussionReplyView }) {
  if (reply.reply_to) {
    return (
      <a
        className="my-2 flex min-w-0 items-center gap-1.5 border-l-2 border-border pl-3 text-[13px] text-muted-foreground hover:text-foreground"
        href={replyFragment(reply.discussion_id, reply.reply_to.id)}
      >
        <CornerLeftUp className="size-3 shrink-0" />
        <span className="max-w-[45%] shrink-0 truncate font-medium text-foreground">
          {discussionAuthorName(reply.reply_to.author)}
        </span>
        <span className="truncate">
          {compactDiscussionSummary(reply.reply_to.body_markdown)}
        </span>
      </a>
    )
  }
  if (!reply.optimistic_reply_to_reply_id) return null
  return (
    <span className="my-2 flex items-center gap-1.5 border-l-2 border-border pl-3 text-[13px] text-muted-foreground">
      <CornerLeftUp className="size-3 shrink-0" />
      Replying to an earlier message
    </span>
  )
}

function DiscussionBoundary({
  label,
  unread = false,
}: {
  label: string
  unread?: boolean
}) {
  return (
    <div
      className={cn(
        'my-3 flex items-center gap-3 text-xs font-semibold',
        unread ? 'text-foreground' : 'text-muted-foreground',
      )}
    >
      <hr
        aria-label={unread ? 'New replies' : `Messages from ${label}`}
        className={cn('h-px flex-1 border-0', unread ? 'bg-foreground/60' : 'bg-border')}
        suppressHydrationWarning
      />
      <span suppressHydrationWarning>{label}</span>
      <span className={cn('h-px flex-1', unread ? 'bg-foreground/60' : 'bg-border')} />
    </div>
  )
}
