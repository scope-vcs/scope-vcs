import { TemporaryFailureError } from '@/api/temporary-failure'
import type { RequestParams } from '@/api/types'
import { prepareMarkdown } from '@/features/markdown/markdown-drawing-resource'
import { loadRequestDiscussion, requestDiscussionCacheKey } from '@/features/requests/discussion/request-discussion-cache'
import type { RequestDiscussionPage } from '@/features/requests/discussion/request-discussion-types'
import { loadRequestDiscussionPage } from './-request-discussion-actions'

export async function loadRequestDiscussionFirstPage(data: RequestParams, discussionId?: string) {
  const page = await loadRequestDiscussionPage({ data: { ...data, discussion_id: discussionId } })
  const texts = page?.discussions.flatMap(({ body_markdown, latest_replies }) => [
    body_markdown, ...latest_replies.map((reply) => reply.body_markdown),
  ]) ?? []
  await prepareMarkdown(texts.map((source) => ({ source })))
  return page
}

export function loadRequestDiscussionRoute(
  data: RequestParams,
  scope: string,
  viewerId: string | null,
  discussionId?: string,
  started?: Promise<RequestDiscussionPage | null>,
) {
  let pending = started
  const available = loadRequestDiscussion({
    key: requestDiscussionCacheKey({ repoId: scope, requestId: data.request_id, viewerId: viewerId ?? 'anonymous' }),
    focusedDiscussionId: discussionId,
    load: () => {
      const page = pending ?? loadRequestDiscussionFirstPage(data, discussionId)
      pending = undefined
      return page
    },
  })
  return available === true ? true : available.catch((error: unknown) => error instanceof TemporaryFailureError)
}
