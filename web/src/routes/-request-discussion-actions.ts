import type { RequestDiscussionThreadActions } from '@/features/requests/discussion/use-request-discussion-replies'
import { loadOptionalResource } from '@/api/http'
import {
  parseCreateReplyInput,
  parseDiscussionActionInput,
  parseLoadDiscussionChangesInput,
  parseLoadDiscussionsInput,
  parseLoadRepliesInput,
  parseMarkDiscussionReadInput,
} from '@/api/request-inputs'
import {
  createRequestDiscussionReplyForRequest,
  loadRequestDiscussionChangesForRequest,
  loadRequestDiscussionRepliesForRequest,
  loadRequestDiscussionsForRequest,
  markRequestDiscussionReadForRequest,
  reopenAndReplyToRequestDiscussionForRequest,
  transitionRequestDiscussionForRequest,
} from '@/features/requests/discussion/request-discussion-api'
import { includeFocusedDiscussion } from '@/features/requests/discussion/request-discussion-model'
import { createServerFn } from '@tanstack/react-start'

export const loadRequestDiscussionPage = createServerFn({ method: 'GET' })
  .validator(parseLoadDiscussionsInput)
  .handler(async ({ data }) => {
    const [page, focused] = await Promise.all([
      loadOptionalResource(() => loadRequestDiscussionsForRequest({
        owner: data.owner,
        repo: data.repo,
        request_id: data.request_id,
      })),
      data.discussion_id
        ? loadOptionalResource(() => loadRequestDiscussionsForRequest(data))
        : Promise.resolve(null),
    ])
    return includeFocusedDiscussion(page, focused)
  })

export const loadRequestDiscussionChanges = createServerFn({ method: 'GET' })
  .validator(parseLoadDiscussionChangesInput)
  .handler(({ data }) => loadRequestDiscussionChangesForRequest(data))

export const markDiscussionRead = createServerFn({ method: 'POST' })
  .validator(parseMarkDiscussionReadInput)
  .handler(({ data }) => markRequestDiscussionReadForRequest(data))

const loadReplies = createServerFn({ method: 'GET' })
  .validator(parseLoadRepliesInput)
  .handler(({ data }) => loadRequestDiscussionRepliesForRequest(data))

const createReply = createServerFn({ method: 'POST' })
  .validator(parseCreateReplyInput)
  .handler(({ data }) => createRequestDiscussionReplyForRequest(data))

export const resolveDiscussion = createServerFn({ method: 'POST' })
  .validator(parseDiscussionActionInput)
  .handler(({ data }) => transitionRequestDiscussionForRequest(data, 'resolve'))

export const reopenDiscussion = createServerFn({ method: 'POST' })
  .validator(parseDiscussionActionInput)
  .handler(({ data }) => transitionRequestDiscussionForRequest(data, 'reopen'))

const reopenAndReply = createServerFn({ method: 'POST' })
  .validator(parseCreateReplyInput)
  .handler(({ data }) => reopenAndReplyToRequestDiscussionForRequest(data))

export const requestDiscussionThreadActions: RequestDiscussionThreadActions = {
  createReply: (data) => createReply({ data }),
  loadReplies: (data) => loadReplies({ data }),
  reopenAndReply: (data) => reopenAndReply({ data }),
}
