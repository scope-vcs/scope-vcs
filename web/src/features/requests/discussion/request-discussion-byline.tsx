import type { ReactNode } from 'react'
import { useRequestState } from '../detail/request-state-context'
import {
  discussionAuthorName,
  discussionAuthorUserId,
  discussionAuthorSourceLabel,
  discussionAuthorSourceUrl,
  type DiscussionAuthor,
} from './request-discussion-author'
import { RelativeTimestamp } from '@/components/timestamp'

export function RequestDiscussionByline({
  author,
  children,
  createdAtUnix,
}: {
  author: DiscussionAuthor
  children?: ReactNode
  createdAtUnix: number
}) {
  const { state } = useRequestState()
  const requestAuthorId = state?.detail.request.author_user_id
  const sourceUrl = discussionAuthorSourceUrl(author)
  return (
    <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1">
      <span className="text-[13px] font-semibold [overflow-wrap:anywhere]">
        {discussionAuthorName(author)}
      </span>
      {requestAuthorId && discussionAuthorUserId(author) === requestAuthorId ? (
        <span className="text-xs text-muted-foreground">Author</span>
      ) : null}
      <RelativeTimestamp
        className="whitespace-nowrap text-xs text-muted-foreground"
        value={createdAtUnix}
      />
      {sourceUrl && (
        <a
          aria-label={discussionAuthorSourceLabel(author) ?? undefined}
          className="whitespace-nowrap text-[13px] text-muted-foreground underline-offset-2 hover:text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
          href={sourceUrl}
          rel="noreferrer"
          target="_blank"
        >
          via GitHub
        </a>
      )}
      {children}
    </div>
  )
}
