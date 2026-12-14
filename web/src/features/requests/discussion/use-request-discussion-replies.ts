import { resourceErrorMessage } from '../../../lib/use-cached-resource'
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from 'react'
import { useAuth } from '@clerk/tanstack-react-start'
import { useRepoLayout } from '../../repo-detail/repo-layout-context'
import { repoResourceScope } from '../../repo-detail/repo-resource-scope'
import { requestQueueResource } from '../workspace/request-queue-cache'
import { repoResourceKey } from '../../repo-detail/repo-resource'
import { runRequestContentSubmission } from '../attachments/request-attachment-drafts'
import { useReplyDraftSubmission } from '../attachments/request-attachment-context'
import {
  createRequestDiscussionReplyReads,
  openRequestDiscussionReplies,
  requestDiscussionRepliesResource,
} from './request-discussion-replies-resource'
import type {
  CreateReplyInput,
  LoadRepliesInput,
  RequestDiscussionRepliesPage,
} from './request-discussion-api'
import {
  acknowledgeReply,
  hasLoadedAllUnreadContent,
  insertOptimisticReply,
  markReplyFailed,
  mergeDiscussionReplies,
  updateReplyPage,
} from './request-discussion-replies-model'
import type {
  RequestDiscussion,
  RequestDiscussionReplyMutation,
  RequestDiscussionReplyView,
  RequestDiscussionView,
} from './request-discussion-types'

export type RequestDiscussionThreadActions = {
  createReply: (
    input: CreateReplyInput,
  ) => Promise<RequestDiscussionReplyMutation>
  loadReplies: (input: LoadRepliesInput) => Promise<RequestDiscussionRepliesPage>
  reopenAndReply: (
    input: CreateReplyInput,
  ) => Promise<RequestDiscussionReplyMutation>
}

export function useRequestDiscussionReplies({
  actions,
  actor,
  canReply,
  canResolve,
  discussion,
  onExpandedChange,
  onPatch,
  params,
}: {
  actions: RequestDiscussionThreadActions
  actor: { handle: string; id: string }
  canReply: boolean
  canResolve: boolean
  discussion: RequestDiscussionView
  onExpandedChange: (discussionId: string, expanded: boolean) => void
  onPatch: (discussion: RequestDiscussion) => void
  params: { owner: string; repo: string; request_id: string }
}) {
  const { userId } = useAuth()
  const { repo } = useRepoLayout()
  const key = repoResourceKey(repoResourceScope(repo, actor.id), params.request_id, discussion.id)
  const session = useMemo(() => openRequestDiscussionReplies(key), [key])
  const subscribe = useCallback((listener: () => void) => requestDiscussionRepliesResource.subscribe(key, listener), [key])
  const read = useCallback(() => requestDiscussionRepliesResource.peek(key) ?? session, [key, session])
  const replyState = useSyncExternalStore(subscribe, read, () => session)
  const setReplyState = session.update
  const [quotedReply, setQuotedReply] = useState<RequestDiscussionReplyView | null>(null)
  const failedId = replyState.replies.find((reply) => reply.pending === 'failed')?.id
  const submissionId = useReplyDraftSubmission(failedId ? discussion.id : null)

  useEffect(() => {
    if (!failedId || submissionId === failedId) return
    setReplyState((current) => {
      const replies = current.replies.filter((reply) => reply.id !== failedId || reply.pending !== 'failed')
      return replies.length === current.replies.length
        ? current
        : { replies, page: { ...current.page, error: null } }
    })
  }, [failedId, submissionId, setReplyState])

  const availableReplies = mergeDiscussionReplies(
    replyState.replies,
    discussion.latest_replies,
  )
  const loadingReplies = replyState.page.loading
  const replyError = replyState.page.error
  const loadedReplyCount = availableReplies.filter(
    (reply) => !reply.pending,
  ).length
  const olderReplyCount = Math.max(
    discussion.reply_count - loadedReplyCount,
    0,
  )
  const hasOlderReplies = olderReplyCount > 0
  const { loadOlderReplies, loadReplyTarget } = createRequestDiscussionReplyReads(
    session,
    (page) => actions.loadReplies({ ...params, discussion_id: discussion.id, ...page }),
    discussion.latest_replies,
    hasOlderReplies,
  )

  async function postReply(
    body: string,
    clientReplyId: string,
    options: {
      replyToReplyId?: string | null
      retryReference?: RequestDiscussionReplyView['reply_to']
      waitAfterReply?: boolean
    } = {},
  ) {
    return runRequestContentSubmission(clientReplyId, async () => {
    const replyToReplyId = options.replyToReplyId === undefined
      ? quotedReply?.id ?? null
      : options.replyToReplyId
    const waitAfterReply = options.waitAfterReply ?? false
    const replyTarget = options.replyToReplyId === undefined ? quotedReply : options.retryReference ?? null
    const optimistic = optimisticReply({
      actor,
      body,
      clientReplyId,
      discussion,
      replyTarget,
      replyToReplyId,
      waitAfterReply,
    })
    setReplyState((current) =>
      insertOptimisticReply(
        current,
        optimistic,
        discussion.latest_replies,
      ),
    )
    const input = {
      ...params,
      body_markdown: body,
      client_reply_id: clientReplyId,
      discussion_id: discussion.id,
      reply_to_reply_id: replyToReplyId,
      wait_after_reply: waitAfterReply,
    }
    try {
      const result = await (
        discussion.status === 'Resolved'
          ? actions.reopenAndReply(input)
          : actions.createReply(input)
      )
      setReplyState((current) =>
        acknowledgeReply(current, clientReplyId, result.reply),
      )
      onPatch(result.discussion)
      onExpandedChange(discussion.id, true)
      setQuotedReply(null)
      if (waitAfterReply) {
        requestQueueResource.invalidateFor(repoResourceScope(repo, userId ?? null), [{ topic: 'requestList' }])
      }
      return true
    } catch (error) {
      setReplyState((current) =>
        updateReplyPage(markReplyFailed(current, clientReplyId), {
          error: resourceErrorMessage(error, 'Reply could not be posted.'),
        }),
      )
      return false
    }
    })
  }

  const canPostReply =
    canReply && (discussion.status !== 'Resolved' || canResolve)
  const rootUnread =
    discussion.opened_position > discussion.read_through_position

  return {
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
    unreadContentFullyExposed:
      hasLoadedAllUnreadContent(
        availableReplies,
        discussion.read_through_position,
        discussion.unread_count,
        rootUnread,
      ),
  }
}

function optimisticReply({
  actor,
  body,
  clientReplyId,
  discussion,
  replyTarget,
  replyToReplyId,
  waitAfterReply,
}: {
  actor: { handle: string; id: string }
  body: string
  clientReplyId: string
  discussion: RequestDiscussion
  replyTarget: RequestDiscussionReplyView | RequestDiscussionReplyView['reply_to']
  replyToReplyId: string | null
  waitAfterReply: boolean
}): RequestDiscussionReplyView {
  return {
    author: { kind: 'user', id: actor.id, handle: actor.handle },
    body_markdown: body,
    created_at_unix: Math.floor(Date.now() / 1000),
    discussion_id: discussion.id,
    id: clientReplyId,
    optimistic_reply_to_reply_id: replyTarget ? undefined : replyToReplyId ?? undefined,
    optimistic_wait_after_reply: waitAfterReply || undefined,
    pending: 'sending',
    position: Number.MAX_SAFE_INTEGER,
    reply_to: replyTarget
      ? {
          author: replyTarget.author,
          body_markdown: replyTarget.body_markdown,
          id: replyTarget.id,
          position: replyTarget.position,
        }
      : null,
  }
}
