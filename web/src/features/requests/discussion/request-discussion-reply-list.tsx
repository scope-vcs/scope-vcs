import { Badge } from '@/components/ui/badge'
import { cn } from '@/lib/utils'
import { Button } from '@/components/ui/button'
import { Reply, RotateCcw } from 'lucide-react'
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
  quoteId,
  discussionCreatedAtUnix,
  onQuote,
  onRetry,
  readThroughPosition,
  replies,
  showUnreadBoundary,
}: {
  canReply: boolean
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
              canReply={canReply}
              adjacent={previousReply !== null && previousReply.id === (reply.reply_to?.id ?? reply.optimistic_reply_to_reply_id)}
              selected={quoteId === reply.id}
              grouped={grouped}
              onQuote={onQuote}
              onRetry={onRetry}
              reply={reply}
            />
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
  adjacent,
  canReply,
  selected,
  grouped,
  onQuote,
  onRetry,
  reply,
}: {
  canReply: boolean
  adjacent: boolean
  selected: boolean
  grouped: boolean
  onQuote: (reply: RequestDiscussionReplyView) => void
  onRetry: (reply: RequestDiscussionReplyView) => void
  reply: RequestDiscussionReplyView
}) {
  const replyLabel = `Reply to ${discussionAuthorName(reply.author)}`
  return (
    <div
      className={cn(
        'group/reply relative -ml-2 min-w-0 scroll-mt-32 rounded-md py-1 pl-2 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring',
        !grouped && 'mt-2',
        canReply && !reply.pending && 'min-h-8 pr-9 pointer-coarse:pr-11 pointer-coarse:min-h-11 hover:bg-muted/40 focus-within:bg-muted/40',
        selected && 'bg-muted/60',
      )}
      id={`reply-${reply.id}`}
      tabIndex={-1}
    >
      {adjacent ? (
        <span className="sr-only">
          Replying to {reply.reply_to ? discussionAuthorName(reply.reply_to.author) : 'the previous message'}
        </span>
      ) : <ReplyReference reply={reply} />}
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
      <RequestDiscussionMarkdown
        className={cn(REQUEST_DISCUSSION_CONTENT_CLASS, 'text-[15px] leading-6', !grouped && 'mt-1')}
        source={reply.body_markdown}
      />
      {canReply && !reply.pending ? (
        <Button
          aria-label={replyLabel}
          className="absolute top-0 right-0 text-muted-foreground pointer-fine:opacity-0 group-hover/reply:opacity-100 group-focus-within/reply:opacity-100 focus-visible:-outline-offset-2 pointer-coarse:size-11"
          title={replyLabel}
          onClick={() => onQuote(reply)}
          size="icon-sm"
          type="button"
          variant="ghost"
        >
          <Reply />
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
  const target = reply.reply_to
  if (!target && !reply.optimistic_reply_to_reply_id) return null
  return (
    <div className="mb-1 flex max-w-[68ch] min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
      <span aria-hidden className="mt-2 ml-1 h-2 w-3 shrink-0 rounded-tl border-t border-l border-border-strong" />
      {target ? (
        <a
          className="flex min-w-0 items-center gap-1.5 hover:text-foreground"
          href={replyFragment(reply.discussion_id, target.id)}
        >
          <span className="max-w-[45%] shrink-0 truncate font-medium">
            {discussionAuthorName(target.author)}
          </span>
          <span className="truncate">{compactDiscussionSummary(target.body_markdown)}</span>
        </a>
      ) : 'Replying to an earlier message'}
    </div>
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
