import type { RepoLiveState, RepoParams } from '@/api/types'
import type {
  RequestActorSummaryResponse,
  RequestDetailResponse,
} from '@/api/types.generated'
import { useMemo, type ReactNode } from 'react'
import { repoResourceScope } from '../../repo-detail/repo-resource-scope'
import type { RequestDiscussionActions } from './request-discussion-store'
import { RequestDiscussionWorkbench } from './request-discussion-workbench'

type RequestDiscussionViewProps = {
  viewer: RequestActorSummaryResponse | null
  viewerId: string | null
  actions: RequestDiscussionActions
  detail: RequestDetailResponse
  focusedDiscussionId?: string
  live: RepoLiveState
  params: RepoParams
  pending: ReactNode
  unavailable: ReactNode
}

export function RequestDiscussionView({
  viewer,
  viewerId,
  actions,
  detail,
  focusedDiscussionId,
  live,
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
