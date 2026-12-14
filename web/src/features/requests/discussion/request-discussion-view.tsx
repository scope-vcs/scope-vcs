import type { RepoLiveState, RepoParams } from '@/api/types'
import type {
  RequestActorSummaryResponse,
  RequestDetailResponse,
} from '@/api/types.generated'
import { useMemo, type ReactNode } from 'react'
import { repoResourceScope } from '../../repo-detail/repo-resource-scope'
import type {
  CreateDiscussionInput,
  LoadDiscussionsInput,
  MarkDiscussionReadInput,
} from './request-discussion-api'
import type { RequestDiscussionActions } from './request-discussion-store'
import type {
  RequestDiscussionChanges,
  RequestDiscussionMutation,
  RequestDiscussionPage,
} from './request-discussion-types'
import { RequestDiscussionWorkbench } from './request-discussion-workbench'

type RequestDiscussionViewProps = {
  viewer: RequestActorSummaryResponse | null
  viewerId: string | null
  createDiscussion: (input: CreateDiscussionInput) => Promise<RequestDiscussionMutation>
  detail: RequestDetailResponse
  focusedDiscussionId?: string
  live: RepoLiveState
  loadDiscussions: (input: LoadDiscussionsInput) => Promise<RequestDiscussionPage>
  loadDiscussionFirstPage: (input: LoadDiscussionsInput) => Promise<RequestDiscussionPage | null>
  loadDiscussionChanges: (input: {
    after: number
    owner: string
    repo: string
    request_id: string
  }) => Promise<RequestDiscussionChanges>
  markDiscussionRead: (input: MarkDiscussionReadInput) => Promise<unknown>
  params: RepoParams
  pending: ReactNode
  unavailable: ReactNode
}

export function RequestDiscussionView({
  viewer,
  viewerId,
  createDiscussion,
  detail,
  focusedDiscussionId,
  live,
  loadDiscussions,
  loadDiscussionFirstPage,
  loadDiscussionChanges,
  markDiscussionRead,
  params,
  pending,
  unavailable,
}: RequestDiscussionViewProps) {
  const { request } = detail
  const actor = useMemo(() => ({
    handle: viewer?.handle ?? 'Anonymous',
    id: viewer?.id ?? 'anonymous',
  }), [viewer?.handle, viewer?.id])
  const requestParams = useMemo(() => ({
    owner: params.owner,
    repo: params.repo,
    request_id: request.id,
  }), [params.owner, params.repo, request.id])
  const actions: RequestDiscussionActions = useMemo(() => ({
    create: createDiscussion,
    load: loadDiscussions,
    loadFirstPage: loadDiscussionFirstPage,
    loadChanges: loadDiscussionChanges,
    markRead: markDiscussionRead,
  }), [
    createDiscussion,
    loadDiscussionChanges,
    loadDiscussions,
    loadDiscussionFirstPage,
    markDiscussionRead,
  ])
  return (
    <RequestDiscussionWorkbench
      actions={actions}
      actor={actor}
      focusedDiscussionId={focusedDiscussionId}
      params={requestParams}
      pending={pending}
      repoId={repoResourceScope(live.repo, viewerId)}
      viewerId={viewerId ?? 'anonymous'}
      request={request}
      unavailable={unavailable}
    />
  )
}
